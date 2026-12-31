//! Recover only from the executor's immutable launch data. Names alone are
//! reusable, a failed inspect is not evidence that a container disappeared,
//! and a partial Compose project must never be treated as healthy.
use super::*;
use std::collections::BTreeSet;

const MISMATCH: crate::language::Msg = crate::language::Msg("server.service_action.binding");

pub(crate) struct Observation {
    pub ids: Vec<String>,
    pub complete: bool,
    publisher: Option<String>,
    shared: Option<String>,
}

impl Observation {
    pub(crate) async fn verify_ports(&self, item: &Deployment) -> Result<()> {
        let cfg = &item.config;
        // Compare the exact mappings used by Docker/Compose. When the
        // public and local TCP port coincide there is only one wildcard
        // binding. A different interface or an extra publication is unsafe.
        let mut expected = cfg
            .mappings()
            .into_iter()
            .map(|mapping| {
                if mapping.contains('/') {
                    mapping
                } else {
                    format!("{mapping}/tcp")
                }
            })
            .collect::<BTreeSet<_>>();
        if let Some(dns) = &cfg.dns {
            for protocol in ["tcp", "udp"] {
                expected.insert(format!("{}:53:1053/{protocol}", dns.address));
            }
        }
        let publisher = self
            .publisher
            .as_deref()
            .ok_or(crate::language::Msg("server.ops.published_ports"))?;
        // Check every observed ID, including side services with no bindings.
        // Inspect only the port table and namespace, never the environment.
        let raw = command(
            docker()
                .args([
                    "container",
                    "inspect",
                    "--format",
                    "{{.Id}}|{{.HostConfig.NetworkMode}}|{{json .NetworkSettings.Ports}}",
                ])
                .args(&self.ids),
            8,
        )
        .await?;
        self.check_bindings(&raw, publisher, &expected)
    }

    fn check_bindings(
        &self,
        raw: &str,
        publisher: &str,
        expected: &BTreeSet<String>,
    ) -> Result<()> {
        let mut remaining = self.ids.iter().map(String::as_str).collect::<BTreeSet<_>>();
        ensure!(
            remaining.contains(publisher) && remaining.len() == self.ids.len(),
            MISMATCH
        );
        for line in raw.lines() {
            let (id, fields) = line.split_once('|').ok_or(MISMATCH)?;
            let (mode, ports) = fields.split_once('|').ok_or(MISMATCH)?;
            ensure!(remaining.remove(id), MISMATCH);
            let ports: serde_json::Value =
                serde_json::from_str(ports).map_err(|error| MISMATCH.because(error))?;
            let shared = Some(id) == self.shared.as_deref();
            if shared {
                ensure!(mode.strip_prefix("container:") == Some(publisher), MISMATCH);
                if ports.is_null() {
                    continue;
                }
            } else {
                ensure!(
                    !mode.is_empty() && mode != "host" && !mode.starts_with("container:"),
                    MISMATCH
                );
            }
            let actual = Self::port_table(&ports)?;
            if id == publisher || (shared && !actual.is_empty()) {
                ensure!(&actual == expected, MISMATCH);
            } else {
                ensure!(actual.is_empty(), MISMATCH);
            }
        }
        ensure!(remaining.is_empty(), MISMATCH);
        Ok(())
    }

    fn port_table(ports: &serde_json::Value) -> Result<BTreeSet<String>> {
        let mut actual = BTreeSet::new();
        for (target, bindings) in ports.as_object().ok_or(MISMATCH)? {
            if bindings.is_null() {
                // EXPOSE alone does not publish on the host.
                continue;
            }
            for binding in bindings.as_array().ok_or(MISMATCH)? {
                let ip = binding["HostIp"]
                    .as_str()
                    .ok_or(MISMATCH)?
                    .parse::<std::net::Ipv4Addr>()
                    .map_err(|error| MISMATCH.because(error))?;
                let port = binding["HostPort"]
                    .as_str()
                    .ok_or(MISMATCH)?
                    .parse::<u16>()
                    .map_err(|error| MISMATCH.because(error))?;
                ensure!(actual.insert(format!("{ip}:{port}:{target}")), MISMATCH);
            }
        }
        Ok(actual)
    }
}

pub(crate) async fn inspect(root: &Path, item: &mut Deployment) -> Result<Observation> {
    let owner = item.config.runtime();
    let dir = control_dir(root, item);
    let release = &item.runtime.release;
    ensure!(
        release.len() == 32 && release.bytes().all(|c| c.is_ascii_hexdigit()),
        crate::language::Msg("server.ops.release_record")
    );
    let single = item.config.method == Method::Docker;
    let images: BTreeMap<String, String> = if single {
        BTreeMap::from([(
            owner.clone(),
            String::from_utf8(read_limited(&dir.join("image"), 128)?)?,
        )])
    } else {
        ensure!(
            item.config.method == Method::Compose,
            crate::language::Msg("server.ops.container_expected")
        );
        let images: BTreeMap<String, String> =
            serde_json::from_slice(&read_limited(&dir.join("compose-images.json"), 16384)?)?;
        let model: serde_json::Value =
            serde_json::from_slice(&read_limited(&dir.join("compose.json"), 1024 * 1024)?)?;
        let services = model["services"]
            .as_object()
            .ok_or(crate::language::Msg("server.ops.compose_services"))?;
        ensure!(
            images.len() == services.len()
                && services.keys().all(|service| images.contains_key(service)),
            crate::language::Msg("server.ops.compose_release")
        );
        images
    };
    ensure!(
        !images.is_empty() && images.values().all(|id| crate::versions::image_id(id)),
        crate::language::Msg("server.ops.release_images")
    );
    let ids: Vec<String> = if single {
        container_id(&owner).await?.into_iter().collect()
    } else {
        command(
            docker().args([
                "ps",
                "--all",
                "--quiet",
                "--no-trunc",
                "--filter",
                &format!("label=com.docker.compose.project={owner}"),
            ]),
            10,
        )
        .await?
        .lines()
        .map(str::to_owned)
        .collect()
    };
    ensure!(
        ids.len() <= images.len(),
        crate::language::Msg("server.ops.foreign")
    );
    let mut targets = BTreeMap::new();
    let mut publisher = None;
    let mut shared = None;
    // AdGuard Home shares the DNS gateway's network namespace. Only the
    // gateway owns host mappings, including the loopback management port.
    let publishes = if item.config.template == "adguard-home" {
        "dns"
    } else {
        &item.config.service
    };
    let mut complete = ids.len() == images.len();
    for id in &ids {
        ensure!(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            crate::language::Msg("server.gateway.container_id")
        );
        let row=command(docker().args(["container","inspect","--format",
            r#"{{.Id}}|{{.Name}}|{{index .Config.Labels "io.arivo.instance"}}|{{index .Config.Labels "io.arivo.release"}}|{{index .Config.Labels "com.docker.compose.project"}}|{{index .Config.Labels "com.docker.compose.service"}}|{{.Image}}|{{.State.Status}}"#, id]),8).await?;
        let fields = row.split('|').collect::<Vec<_>>();
        let [actual, name, label, tag, project, service, image, status] = fields.as_slice() else {
            bail!(crate::language::Msg("server.ops.docker_owner"))
        };
        let name = docker_name(name.trim_start_matches('/'))?;
        let target = format!("docker:{name}");
        let legacy = single
            && tag.is_empty()
            && !item.runtime.launch_unverified()
            && item.runtime.targets == [target.clone()];
        let expected = if single {
            owner.as_str()
        } else {
            ident(service)?
        };
        ensure!(
            *actual == id
                && *label == owner
                && if single {
                    name == owner && (legacy || *tag == release)
                } else {
                    *project == owner && *tag == &release[..12]
                }
                && images
                    .get(expected)
                    .is_some_and(|expected_image| expected_image == image)
                && targets.insert(expected.to_owned(), target).is_none(),
            crate::language::Msg("server.ops.docker_mismatch")
        );
        if single || expected == publishes {
            publisher = Some(id.to_owned());
        } else if item.config.template == "adguard-home" && expected == "app" {
            shared = Some(id.to_owned());
        }
        complete &= *status == "running";
    }
    item.runtime.targets = targets.into_values().collect();
    item.runtime.primary = None;
    item.runtime.endpoint = None;
    item.runtime.path_targets.clear();
    item.runtime.tcp_targets.clear();
    item.runtime.running = complete;
    Ok(Observation {
        ids,
        complete,
        publisher,
        shared,
    })
}

pub(super) async fn stop(root: &Path, item: &Deployment) -> Result<()> {
    // Identify *all* resources before mutating any. Never run compose down
    // over a partly created project, delete volumes or act on a recycled name.
    let mut candidate = item.clone();
    let observed = inspect(root, &mut candidate).await?;
    if observed.ids.is_empty() {
        return Ok(());
    }
    for id in observed.ids {
        command(docker().args(["stop", "--time", "12", &id]), 24).await?;
        command(docker().args(["rm", &id]), 12).await?;
    }
    ensure!(
        inspect(root, &mut candidate).await?.ids.is_empty(),
        crate::language::Msg("server.ops.interrupted")
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_port_metadata_keeps_the_same_public_reason_without_private_input() {
        for value in [
            serde_json::json!({"80/tcp":[{"HostIp":"invalid-private-address","HostPort":"80"}]}),
            serde_json::json!({"80/tcp":[{"HostIp":"127.0.0.1"}]}),
            serde_json::json!({"80/tcp":false}),
        ] {
            let error = Observation::port_table(&value).unwrap_err();
            let reply = crate::problem::executor_reply(&error);
            assert_eq!(reply["presentation"]["key"], MISMATCH.0);
            assert!(!reply.to_string().contains("invalid-private-address"));
        }
    }

    #[test]
    fn shared_namespace_can_only_mirror_the_verified_dns_publisher() -> Result<()> {
        let state = Observation {
            ids: vec!["dns-id".into(), "app-id".into()],
            complete: true,
            publisher: Some("dns-id".into()),
            shared: Some("app-id".into()),
        };
        let ports = r#"{"1053/udp":[{"HostIp":"192.168.10.2","HostPort":"53"}]}"#;
        let expected = BTreeSet::from(["192.168.10.2:53:1053/udp".to_owned()]);
        let check = |peer: &str| {
            state.check_bindings(
                &format!("dns-id|default|{ports}\n{peer}"),
                "dns-id",
                &expected,
            )
        };
        for shared in ["{}", "null", ports, r#"{"3000/tcp":null}"#] {
            check(&format!("app-id|container:dns-id|{shared}"))?;
        }
        for other in [
            "app-id|container:other|{}",
            "app-id|host|{}",
            "app-id|default|{}",
            "other|container:dns-id|{}",
            "dns-id|default|{}",
            "",
            r#"app-id|container:dns-id|{"3000/tcp":[{"HostIp":"0.0.0.0","HostPort":"3000"}]}"#,
        ] {
            assert!(check(other).is_err());
        }
        Ok(())
    }
}
