//! Recover only from the executor's immutable launch data. Names alone are
//! reusable, a failed inspect is not evidence that a container disappeared,
//! and a partial Compose project must never be treated as healthy.
use super::*;

pub(crate) struct Observation {
    pub ids: Vec<String>,
    pub complete: bool,
    primary: Option<String>,
}

impl Observation {
    pub(crate) async fn verify_ports(&self, item: &Deployment) -> Result<()> {
        let cfg = &item.config;
        if !cfg.direct_public && !cfg.ports.iter().any(|port| port.public) {
            return Ok(());
        }
        let id = self
            .primary
            .as_deref()
            .context("Не определён основной контейнер")?;
        let raw = command(
            docker().args([
                "container",
                "inspect",
                "--format",
                "{{json .NetworkSettings.Ports}}",
                id,
            ]),
            8,
        )
        .await?;
        let ports: serde_json::Value = serde_json::from_str(&raw)?;
        let check = |target: u16, host: u16, protocol: &str| -> Result<()> {
            let key = format!("{target}/{protocol}");
            let expected = host.to_string();
            ensure!(
                ports[&key].as_array().is_some_and(|bindings| bindings
                    .iter()
                    .any(|v| v["HostIp"] == "0.0.0.0" && v["HostPort"] == expected)),
                "Docker не подтвердил внешний порт {host}/{protocol}. Сверьте публикацию"
            );
            Ok(())
        };
        if cfg.direct_public {
            check(cfg.port, cfg.publish, "tcp")?;
        }
        for port in cfg.ports.iter().filter(|port| port.public) {
            check(
                port.target,
                port.host,
                match port.protocol {
                    crate::deploy::Protocol::Udp => "udp",
                    crate::deploy::Protocol::Tcp => "tcp",
                },
            )?;
        }
        Ok(())
    }
}

pub(crate) async fn inspect(root: &Path, item: &mut Deployment) -> Result<Observation> {
    let owner = item.config.runtime();
    let dir = control_dir(root, item);
    let release = &item.runtime.release;
    ensure!(
        release.len() == 32 && release.bytes().all(|c| c.is_ascii_hexdigit()),
        "Некорректная запись релиза"
    );
    let single = item.config.method == Method::Docker;
    let images: BTreeMap<String, String> = if single {
        BTreeMap::from([(
            owner.clone(),
            String::from_utf8(read_limited(&dir.join("image"), 128)?)?,
        )])
    } else {
        ensure!(item.config.method == Method::Compose, "Ожидался контейнер");
        let images: BTreeMap<String, String> =
            serde_json::from_slice(&read_limited(&dir.join("compose-images.json"), 16384)?)?;
        let model: serde_json::Value =
            serde_json::from_slice(&read_limited(&dir.join("compose.json"), 1024 * 1024)?)?;
        let services = model["services"]
            .as_object()
            .context("Нет сервисов Compose")?;
        ensure!(
            images.len() == services.len()
                && services.keys().all(|service| images.contains_key(service)),
            "Не удалось сверить состав релиза Compose"
        );
        images
    };
    ensure!(
        !images.is_empty() && images.values().all(|id| crate::versions::image_id(id)),
        "Не удалось подтвердить образы релиза"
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
        "Обнаружены посторонние контейнеры проекта"
    );
    let mut targets = BTreeMap::new();
    let mut primary = None;
    let mut complete = ids.len() == images.len();
    for id in &ids {
        ensure!(
            id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()),
            "Некорректный ID контейнера"
        );
        let row=command(docker().args(["container","inspect","--format",
            r#"{{.Id}}|{{.Name}}|{{index .Config.Labels "io.arivo.instance"}}|{{index .Config.Labels "io.arivo.release"}}|{{index .Config.Labels "com.docker.compose.project"}}|{{index .Config.Labels "com.docker.compose.service"}}|{{.Image}}|{{.State.Status}}"#, id]),8).await?;
        let fields = row.split('|').collect::<Vec<_>>();
        let [actual, name, label, tag, project, service, image, status] = fields.as_slice() else {
            bail!("Docker не подтвердил принадлежность контейнера")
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
            "Контейнер не соответствует инстансу, релизу или образу. Проверьте Docker вручную"
        );
        if single || expected == item.config.service {
            primary = Some(id.to_owned());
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
        primary,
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
        "Не все контейнеры прерванного запуска остановлены"
    );
    Ok(())
}
