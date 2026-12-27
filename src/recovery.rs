//! Restoration always runs as a new, temporary, non-routable Docker project.
//! Revalidate the source and build a fresh model, ignoring container names,
//! mount paths and host networking from the original server.
use super::*;
use data::docker;
use tokio::process::Command;

#[path = "recovery_network.rs"]
mod network;

fn compose(dir: &Path, key: &str) -> Command {
    let mut cmd = program("/usr/bin/docker");
    cmd.current_dir(dir).args([
        "compose",
        "--project-name",
        key,
        "--file",
        "compose.json",
        "--env-file",
        "env",
    ]);
    cmd
}
async fn probe(
    dir: &Path,
    key: &str,
    service: &str,
    db: Option<&str>,
    port: u16,
    health: &str,
    private: Option<(&network::Check, &str)>,
) -> Result<()> {
    let result = output(compose(dir, key).args(["ps", "--quiet", service]), 20, 2048).await?;
    let id = std::str::from_utf8(&result)?.trim();
    ensure!(valid_hash(id), "Восстановленная служба не запустилась");
    if let Some(engine) = db {
        let script = if engine == "postgres" {
            r#"export PGPASSWORD="$POSTGRES_PASSWORD"; exec psql -w -U "${POSTGRES_USER:-postgres}" -d "${POSTGRES_DB:-postgres}" -Atc 'SELECT 1'"#
        } else {
            r#"export MYSQL_PWD="${MARIADB_ROOT_PASSWORD:-$MYSQL_ROOT_PASSWORD}"; exec mariadb -uroot -Nse 'SELECT 1'"#
        };
        ensure!(
            docker(&["exec", id, "sh", "-ec", script]).await?.trim() == "1",
            "Нет ответа на контрольный запрос к базе"
        );
    }
    if port > 0 {
        let addr = docker(&[
            "inspect",
            "--format",
            "{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}",
            id,
        ])
        .await?
        .parse::<std::net::Ipv4Addr>()?;
        ensure!(addr.is_private(), "Ожидался частный адрес тестовой сети");
        if let Some((check, pin)) = private {
            ensure!(
                docker(&["inspect", "--format", "{{.Image}}", id]).await? == pin
                    && docker(&["port", id]).await?.is_empty(),
                "Не совпали образ или изоляция тестового контейнера"
            );
            return check.probe(addr, port).await;
        }
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let limit = tokio::time::Instant::now() + Duration::from_secs(90);
        loop {
            if let Ok(Ok(_)) = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::TcpStream::connect((addr, port)),
            )
            .await
                && (health.is_empty()
                    || client
                        .get(format!("http://{addr}:{port}{health}"))
                        .send()
                        .await
                        .is_ok_and(|r| r.status().is_success() || r.status().is_redirection()))
            {
                break;
            }
            ensure!(
                tokio::time::Instant::now() < limit,
                "Тестовая копия не отвечает на порту приложения"
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    Ok(())
}

type Restored = (Deployment, Value, BTreeMap<String, String>);

fn payload(dir: &Path, row: &Snapshot) -> Result<Restored> {
    let item: Deployment = serde_json::from_slice(&regular(dir, "deployment.json", 1024 * 1024)?)?;
    let cfg = &item.config;
    ensure!(
        cfg.id() == row.id
            && item.runtime.release == row.release
            && item.fingerprint()? == row.fingerprint
            && cfg.method == Method::Compose,
        "Не совпадают настройки инстанса в копии"
    );
    cfg.validate()?;
    let source = regular(dir, "source.yaml", 512 * 1024)?;
    let model = crate::compose::plan(&source, cfg, "recovery")?.model;
    let images: BTreeMap<String, String> =
        serde_json::from_slice(&regular(dir, "images.json", 65536)?)?;
    let vols = model["volumes"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(
        vols == row.volumes.iter().cloned().collect(),
        "Восстановлены не все тома"
    );
    Ok((item, model, images))
}

// Plans for migration always pass through the full generic quarantine.
pub(super) fn model(dir: &Path, row: &Snapshot) -> Result<Restored> {
    let (item, mut model, images) = payload(dir, row)?;
    quarantine(&mut model, &row.volumes.iter().cloned().collect(), &images)?;
    Ok((item, model, images))
}

pub(super) fn quarantine(
    model: &mut Value,
    vols: &BTreeSet<String>,
    images: &BTreeMap<String, String>,
) -> Result<()> {
    let services = model["services"]
        .as_object_mut()
        .context("Нет служб для проверки")?;
    ensure!(
        images.len() == services.len(),
        "Не совпадает список образов"
    );
    for (name, svc) in services {
        ident(name)?;
        ensure!(
            images
                .get(name)
                .is_some_and(|id| crate::versions::image_id(id)),
            "Нужен образ с известным идентификатором"
        );
        let s = svc.as_object_mut().context("Проверьте описание службы")?;
        for key in [
            "ports",
            "networks",
            "restart",
            "build",
            "labels",
            "container_name",
        ] {
            s.remove(key);
        }
        ensure!(
            [
                "privileged",
                "cap_add",
                "devices",
                "network_mode",
                "sysctls",
                "secrets",
                "configs",
                "extra_hosts"
            ]
            .iter()
            .all(|k| !s.contains_key(*k)),
            "Шаблон с системными разрешениями требует отдельного стенда для восстановления"
        );
        for mount in s
            .get("volumes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            ensure!(
                mount
                    .as_str()
                    .and_then(|v| v.split_once(':'))
                    .is_some_and(|(k, _)| vols.contains(k)),
                "Обнаружена внешняя привязка файлов"
            );
        }
        s.insert("restart".into(), json!("no"));
    }
    model["networks"] = json!({"default":{"internal":true}});
    Ok(())
}

async fn load_volume(dir: &Path, key: &str, name: &str, volumes: &mut Vec<String>) -> Result<()> {
    ident(name)?;
    let path = dir.join("volumes").join(name);
    ensure!(
        path.canonicalize()? == path && fs::symlink_metadata(&path)?.is_dir(),
        "Нет данных тома"
    );
    let volume = format!("{key}_{name}");
    docker(&[
        "volume",
        "create",
        "--driver",
        "local",
        "--label",
        &format!("com.docker.compose.project={key}"),
        "--label",
        &format!("com.docker.compose.volume={name}"),
        &volume,
    ])
    .await?;
    let (_, target) = crate::uninstall::volume_stamp(key, &volume).await?;
    ensure!(
        fs::read_dir(&target)?.next().is_none(),
        "Тестовый том занят"
    );
    volumes.push(volume);
    output(
        program("/usr/bin/cp")
            .args(["--archive", "--one-file-system", "--"])
            .arg(path.join("."))
            .arg(&target),
        3600,
        1024,
    )
    .await
    .context("Не удалось восстановить временный том")?;
    Ok(())
}

pub(super) async fn verify(dir: &Path, row: &Snapshot, keep: bool) -> Result<Value> {
    launch(dir, row, keep, model(dir, row)?, None).await
}

pub(super) async fn verify_saved(
    root: &Path,
    dir: &Path,
    row: &Snapshot,
    keep: bool,
) -> Result<Value> {
    let (item, mut model, mut images) = payload(dir, row)?;
    let special = network::Check::for_template(&item.config.template)?;
    if let Some(kind) = &special {
        ensure!(
            !keep,
            "Для этого шаблона выключите сохранение тестового инстанса. Проверка всегда удаляет временные данные"
        );
        kind.prepare(root, dir, &item, &mut model, &mut images)
            .await?;
    }
    quarantine(&mut model, &row.volumes.iter().cloned().collect(), &images)?;
    launch(dir, row, keep, (item, model, images), special).await
}

async fn launch(
    dir: &Path,
    row: &Snapshot,
    keep: bool,
    (item, mut model, images): Restored,
    special: Option<network::Check>,
) -> Result<Value> {
    let base = dir.parent().context("Нет временной папки")?;
    ensure!(
        !keep || trials(base)?.len() < 5,
        "Сначала удалите один из предыдущих тестовых инстансов"
    );
    let temp = tempfile::Builder::new()
        .prefix("rehearsal-")
        .tempdir_in(dir.parent().context("Нет временной папки")?)?;
    let work = temp.path();
    if let Some(kind) = &special {
        kind.mounts(work, &mut model)?;
    }
    let key = format!("arivo-check-{}", uuid::Uuid::new_v4().simple());
    let mut tags = Vec::new();
    let mut volumes = Vec::new();
    let mut launched = false;
    let main_port = if matches!(special, Some(network::Check::Outline { .. })) {
        9091
    } else {
        item.config.port
    };
    let result:Result<Value>=async{
        for name in &row.volumes{
            load_volume(dir,&key,name,&mut volumes).await?;
            model["volumes"][name]=json!({"external":true,"name":format!("{key}_{name}")});
        }
        let mut engines=BTreeMap::new();
        for (index,(name,image)) in images.iter().enumerate(){
            let service=&mut model["services"][name];
            engines.insert(name.clone(),data::database(field(service,"image")));
            let tag=format!("{key}:service{index}");
            docker(&["image","tag",image,&tag]).await.context("Не найден закреплённый образ. Сначала верните его на сервер")?;
            service["image"]=json!(&tag);
            tags.push(tag);
        }
        write_atomic(&work.join("compose.json"),serde_json::to_vec(&model)?,0o600)?;
        let env=if special.is_some(){String::new()}else{item.config.env_text()};
        write_atomic(&work.join("env"),env,0o600)?;
        launched=true;
        output(compose(work,&key).args(["up","--detach","--no-build","--pull","never","--wait","--wait-timeout","120"]),165,256*1024).await.context("Временная копия не прошла проверку запуска Compose")?;
        for (service,db) in &engines{
            let port=if *service==item.config.service{main_port}else{0};
            let private=special.as_ref().map(|kind|(kind,images[service].as_str()));
            probe(work,&key,service,*db,port,&item.config.health,private).await?;
        }
        Ok(json!({"isolated":true,"services":images.len(),"databases":engines.values().flatten().count(),
            "volumes":row.volumes.len(),"port":main_port,"exports":row.exports.len()}))
    }.await;
    if result.is_ok() && keep {
        let marker = Trial {
            key: key.clone(),
            id: row.id.clone(),
            created: now(),
            snapshot: row.snapshot.clone(),
            volumes: volumes.clone(),
            tags: tags.clone(),
        };
        let persist = (|| -> Result<()> {
            write_atomic(
                &work.join("trial.json"),
                serde_json::to_vec(&marker)?,
                0o600,
            )?;
            fs::rename(work, base.join(&key))?;
            Ok(())
        })();
        if persist.is_ok() {
            let mut proof = result?;
            proof["trial"] = marker.public();
            return Ok(proof);
        }
        cleanup(work, &key, launched, &volumes, &tags).await?;
        persist?;
    }
    cleanup(work, &key, launched, &volumes, &tags).await?;
    result
}

#[derive(Serialize, Deserialize)]
struct Trial {
    key: String,
    id: String,
    snapshot: String,
    created: i64,
    volumes: Vec<String>,
    tags: Vec<String>,
}
impl Trial {
    fn public(&self) -> Value {
        json!({"key":self.key,"id":self.id,"snapshot":self.snapshot,"created":self.created})
    }
    fn load(base: &Path, key: &str) -> Result<Self> {
        ensure!(
            key.strip_prefix("arivo-check-")
                .is_some_and(|s| s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())),
            "Неизвестный тестовый инстанс"
        );
        let value: Self = serde_json::from_slice(&regular(&base.join(key), "trial.json", 65536)?)?;
        ensure!(
            value.key == key
                && value
                    .volumes
                    .iter()
                    .all(|v| v.starts_with(&format!("{key}_")))
                && value
                    .tags
                    .iter()
                    .all(|t| t.starts_with(&format!("{key}:service"))),
            "Некорректный тестовый проект"
        );
        Ok(value)
    }
}
pub(super) fn trials(base: &Path) -> Result<Vec<Value>> {
    let mut list = Vec::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let key = entry.file_name();
        let name = key.to_string_lossy();
        if name.starts_with("arivo-check-") {
            list.push(Trial::load(base, &name)?.public());
        }
    }
    Ok(list)
}
pub(super) async fn discard(base: &Path, id: &str, key: &str) -> Result<Value> {
    let trial = Trial::load(base, key)?;
    ensure!(trial.id == id, "Проверьте выбранный инстанс");
    let work = base.join(key);
    cleanup(&work, key, true, &trial.volumes, &trial.tags).await?;
    crate::uninstall::purge_tree(&work)?;
    Ok(json!({"discarded":true}))
}

async fn cleanup(
    work: &Path,
    key: &str,
    launched: bool,
    volumes: &[String],
    tags: &[String],
) -> Result<()> {
    let mut cleaned = true;
    if launched {
        cleaned &= output(
            compose(work, key).args(["down", "--volumes", "--timeout", "15"]),
            120,
            256 * 1024,
        )
        .await
        .is_ok();
    }
    for volume in volumes {
        cleaned &= docker(&["volume", "rm", volume]).await.is_ok();
    }
    for tag in tags {
        cleaned &= docker(&["image", "rm", tag]).await.is_ok();
    }
    ensure!(
        cleaned,
        "Проверьте очистку временного проекта {key}. Рабочий инстанс не менялся"
    );
    Ok(())
}
