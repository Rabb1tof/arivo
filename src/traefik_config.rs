//! Only validated addresses, DNS names and path segments reach the File Provider.
//! The private API is also a generation marker: verify the entire @file namespace.
use super::*;
use crate::node_routes::Kind;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::net::{IpAddr, TcpListener, UdpSocket};

pub(super) struct Settings {
    pub dashboard: bool,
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
    pub origins: BTreeMap<String, String>,
}

impl Config {
    pub fn render(all: &Routes, certs: &Certificates, settings: &Settings) -> Result<Self> {
        crate::node_routes::validate(all)?;
        let hidden = crate::node_routes::shadows(all);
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
            origins: BTreeMap::new(),
        };
        let mut redirects = std::collections::BTreeSet::new();
        let mut sites = false;
        let live_names = all
            .values()
            .filter(|r| r.enabled && !r.external && !r.tcp)
            .map(|r| r.host.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        for (index, (_, route)) in all
            .iter()
            .filter(|(key, r)| {
                !r.external
                    && (r.enabled
                        || (live_names.contains(r.host.as_str())
                            && match r.editor.as_deref() {
                                Some(e) => e.spec.enabled && e.spec.kind == Kind::Http,
                                // A paused site still owns its Compose prefixes.
                                // Parked records have a different table key.
                                None => key.as_str() == r.host && !r.tcp && !r.paths.is_empty(),
                            }))
            })
            .enumerate()
        {
            let editor = route.editor.as_deref();
            if editor.is_none() && hidden.contains(route.host.as_str()) {
                continue;
            }
            let name = editor.map_or_else(|| format!("r{index}"), |r| format!("route-{}", r.id));
            if let Some(rule) = editor {
                if matches!(rule.spec.kind, Kind::Tcp | Kind::Udp) {
                    config.transport(route, rule, &name)?;
                    continue;
                }
                if rule.spec.kind == Kind::Dashboard
                    && (!settings.dashboard
                        || rule.node != "local"
                        || !all.get(&rule.panel).is_some_and(|r| {
                            r.instance == "@panel" && r.enabled && r.redirect_to.is_none()
                        }))
                {
                    continue;
                }
            } else if route.enabled {
                upstream(&route.target)?;
            }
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
                let addr = upstream(&route.target)?;
                let service = guard::service(route, &name);
                config.rules["tcp"]["services"][&service] =
                    json!({"loadBalancer":{"servers":[{"address":addr}]}});
                config.rules["tcp"]["routers"][&name] = json!({
                    "entryPoints":["secure"], "service":service,
                    "rule":format!("HostSNI(`{host}`)"), "tls":{"passthrough":true}
                });
                if !route.terminates_tls() {
                    continue;
                }
            }

            let tls = if let Some((cert, key)) = certs.get(host) {
                config.certificate(host, cert, key, &settings.dir)?;
                if !host.ends_with(".test") && !settings.preview && !redirects.contains(host) {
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
            if let Some(editor) = editor.filter(|e| e.spec.kind == Kind::Dashboard) {
                let replacement = format!(
                    "https://{}/#traefik-dashboard/{}",
                    editor.panel, editor.node
                );
                config.rules["http"]["middlewares"][&name] =
                    json!({"redirectRegex":{"regex":"^https?://.*$","replacement":replacement}});
                for entry in ["web", "secure"] {
                    let mut link = json!({"entryPoints":[entry],"service":"noop@internal","middlewares":[name],
                        "rule":format!("{rule} && (Method(`GET`) || Method(`HEAD`))")});
                    if entry == "secure" {
                        link["tls"] = tls.clone();
                    }
                    config.rules["http"]["routers"][router_name(route, entry, "")] = link;
                }
                continue;
            }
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
            if redirects.insert(host) {
                config.bridge(settings, &middleware, &format!("{kind}:{destination}"));
                config.rules["http"]["routers"][router_name(route, "web", "")] = json!({
                    "entryPoints":["web"], "rule":rule, "service":"bridge", "middlewares":[middleware]
                });
            }
            if let Some(origin) = editor.and_then(|r| r.origin.as_ref()) {
                config.origin(route, origin, &rule, tls, settings)?;
            } else if route.redirect_to.is_some() {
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
        crate::dashboard::configure(
            &mut config.startup,
            &mut config.rules,
            &settings.probe,
            settings.dashboard,
        )?;
        if settings.preview {
            config.isolate()?;
        }
        config.mark(&settings.probe)?;
        Ok(config)
    }

    fn transport(
        &mut self,
        route: &Route,
        rule: &crate::node_routes::Rule,
        name: &str,
    ) -> Result<()> {
        let protocol = rule.spec.protocol();
        let address = upstream(&route.target)?;
        let entry = format!("{protocol}{}", rule.spec.listen);
        self.startup["entryPoints"][&entry] =
            json!({"address":format!("{}/{protocol}",route.host)});
        let service = guard::service(route, name);
        self.rules[protocol]["services"][&service] =
            json!({"loadBalancer":{"servers":[{"address":address}]}});
        let mut router = json!({"entryPoints":[entry],"service":service});
        if rule.spec.kind == Kind::Tcp {
            router["rule"] = json!("HostSNI(`*`)");
        }
        self.rules[protocol]["routers"][name] = router;
        Ok(())
    }

    fn origin(
        &mut self,
        route: &Route,
        origin: &crate::node_routes::Origin,
        rule: &str,
        mut tls: Value,
        settings: &Settings,
    ) -> Result<()> {
        let name = format!("origin{}", origin.address.port());
        self.origins.insert(route.host.clone(), name.clone());
        self.startup["entryPoints"][&name] = json!({"address":origin.address});
        self.rules["tls"]["options"]["origin"] = json!({"sniStrict":true,"minVersion":"VersionTLS13","alpnProtocols":["h2","http/1.1","acme-tls/1"]});
        tls["options"] = json!("origin");
        self.rules["http"]["middlewares"][&name] =
            json!({"ipAllowList":{"sourceRange":[format!("{}/32",origin.client)]}});
        let mut landing = route.clone();
        landing.target.clone_from(&origin.backend);
        landing.paths.clone_from(&origin.paths);
        landing.editor = None;
        landing.tcp = false;
        self.application(&landing, &name, rule, Some(&tls), settings)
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
        let custom = route
            .editor
            .as_deref()
            .map(|r| &r.spec)
            .filter(|s| s.kind == Kind::Http);
        let prefix = custom
            .filter(|s| s.path != "/")
            .map_or("", |s| s.path.as_str());
        let targets = std::iter::once((prefix, &route.target))
            .chain(route.paths.iter().map(|(p, a)| (p.as_str(), a)));
        for (path, target) in targets {
            // A stopped base site needs only its child reservations. Leave
            // unrelated requests on this host at the usual no-match response.
            if !route.enabled && custom.is_none() && path.is_empty() {
                continue;
            }
            let id = router_name(route, entry, path);
            let predicate = if path.is_empty() {
                rule.to_string()
            } else {
                crate::deploy::validate_prefix(path)?;
                format!("{rule} && (Path(`{path}`) || PathPrefix(`{path}/`))")
            };
            let priority = custom.map_or(1 + path.len(), |s| s.weight());
            let mut router =
                json!({"entryPoints":[entry], "rule":predicate,"priority":priority, "service":id});
            router["middlewares"] = if app {
                json!(["authenticate", "cookies", "strip"])
            } else {
                json!(["strip"])
            };
            if let Some(tls) = tls {
                router["tls"] = tls.clone();
            }
            if !route.enabled {
                // Discovery or a temporary stop withdrew the target, not
                // the user's path. Never let a broader rule receive it.
                router["service"] = json!("noop@internal");
                router.as_object_mut().unwrap().remove("middlewares");
                self.rules["http"]["routers"][&id] = router;
                continue;
            }
            if entry.starts_with("origin") {
                router["middlewares"] = json!([entry, "authenticate", "cookies", "strip"]);
            }
            if let Some(s) = custom {
                if s.strip {
                    self.rules["http"]["middlewares"][&id] =
                        json!({"stripPrefix":{"prefixes":[path]}});
                    router["middlewares"] = json!(["authenticate", "cookies", "strip", id]);
                } else if !s.redirect.is_empty() {
                    self.rules["http"]["middlewares"][&id] = json!({"redirectRegex":{
                        "regex":"^https?://.*$","replacement":format!("https://{}{}",route.host,s.redirect)}});
                    router["service"] = json!("noop@internal");
                    router["middlewares"] = json!([id]);
                    self.rules["http"]["routers"][&id] = router;
                    continue;
                }
            }
            let addr = upstream(target)?;
            let service = guard::service(route, &id);
            router["service"] = json!(service);
            self.rules["http"]["routers"][&id] = router;
            self.rules["http"]["services"][&service] = json!({"loadBalancer":{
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
        let mut udp = Vec::new();
        for (name, entry) in self.startup["entryPoints"]
            .as_object_mut()
            .ok_or(crate::language::Msg("server.gateway.listeners"))?
        {
            if entry["address"]
                .as_str()
                .is_some_and(|v| v.ends_with("/udp"))
            {
                let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
                entry["address"] = json!(format!("{}/udp", socket.local_addr()?));
                udp.push(socket);
                continue;
            }
            let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
            let address = socket.local_addr()?;
            if name == "secure" {
                udp.push(UdpSocket::bind(address)?);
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
            } else if let Some((kind, keys)) = [
                ("ipAllowList", &["sourceRange"][..]),
                ("stripPrefix", &["prefixes"][..]),
                ("redirectRegex", &["regex", "replacement"][..]),
            ]
            .into_iter()
            .find(|(kind, _)| spec.get(*kind).is_some())
            {
                ensure!(
                    keys.iter().all(|key| spec[kind][*key] == item[kind][*key]),
                    crate::language::Text {
                        key: "server.checks.handler",
                        args: json!({"id":id})
                    }
                );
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
