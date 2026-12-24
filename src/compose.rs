//! Translate the supported, unprivileged subset into an isolated Compose model.
//! Compose is a privileged client. Never hand it arbitrary files straight from Git.
use crate::{
    deploy::{Config, image},
    util::{ident, safe_file},
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub struct Plan {
    pub model: Value,
    pub changes: Vec<Value>,
    pub builds: Vec<(String, String, String)>,
}
fn named_volume(mount: &str) -> Result<&str> {
    let mut parts = mount.split(':');
    let name = parts.next().unwrap();
    let dest = parts
        .next()
        .context("Разрешены только именованные тома Docker")?;
    ensure!(
        dest.starts_with('/')
            && matches!(parts.next(), None | Some("ro" | "rw"))
            && parts.next().is_none(),
        "Проверьте точку подключения тома"
    );
    ident(name)
}
fn relative(s: &str) -> Result<String> {
    if s == "." {
        return Ok(s.into());
    }
    Ok(safe_file(s.trim_start_matches("./"))?.into())
}

pub fn plan(bytes: &[u8], cfg: &Config, tag: &str) -> Result<Plan> {
    ensure!(bytes.len() <= 256 * 1024, "Файл Compose больше 256 КиБ");
    let raw: Value = serde_yaml_ng::from_slice(bytes).context("Не удалось прочитать Compose")?;
    let map = raw.as_object().context("Нужен объект Compose")?;
    for k in map.keys() {
        ensure!(
            matches!(
                k.as_str(),
                "services" | "version" | "name" | "volumes" | "networks"
            ) || k.starts_with("x-"),
            "Раздел Compose «{k}» требует ручной проверки"
        )
    }
    let mut services = raw["services"]
        .as_object()
        .context("В Compose нет services")?
        .clone();
    ensure!(
        services.len() <= 32 && services.contains_key(&cfg.service),
        "Проверьте целевой сервис Compose"
    );
    let mut changes = vec![];
    let mut builds = vec![];
    let mut volumes = BTreeSet::new();
    if let Some(items) = raw["volumes"].as_object() {
        for (name, item) in items {
            ident(name)?;
            ensure!(
                item.is_null() || item.as_object().is_some_and(|o| o.is_empty()),
                "Поддерживаются только собственные именованные тома"
            );
            volumes.insert(name.to_owned());
        }
    }
    let mut networks = BTreeSet::new();
    if let Some(items) = raw["networks"].as_object() {
        for (name, item) in items {
            ident(name)?;
            ensure!(
                item.is_null() || item.as_object().is_some_and(|o| o.is_empty()),
                "Внешние сети требуют ручного подключения"
            );
            networks.insert(name.to_owned());
        }
    }
    for (name, item) in &mut services {
        ident(name)?;
        let obj = item
            .as_object_mut()
            .context("Некорректное описание сервиса")?;
        for key in obj.keys() {
            ensure!(
                matches!(
                    key.as_str(),
                    "image"
                        | "build"
                        | "container_name"
                        | "ports"
                        | "expose"
                        | "environment"
                        | "depends_on"
                        | "command"
                        | "entrypoint"
                        | "working_dir"
                        | "restart"
                        | "healthcheck"
                        | "init"
                        | "read_only"
                        | "volumes"
                        | "networks"
                        | "stop_grace_period"
                        | "user"
                        | "mem_limit"
                        | "cpus"
                        | "hostname"
                        | "platform"
                        | "tty"
                        | "stdin_open"
                        | "shm_size"
                        | "tmpfs"
                ),
                "Параметр Compose «{key}» требует ручной проверки"
            );
        }
        if let Some(v) = obj.get("volumes") {
            for item in v.as_array().context("Проверьте volumes")? {
                let key = named_volume(
                    item.as_str()
                        .context("Укажите именованный том в формате имя:/путь")?,
                )?;
                ensure!(volumes.contains(key), "Том {key} не объявлен");
            }
        }
        if let Some(v) = obj.get("networks") {
            for item in v
                .as_array()
                .context("Используйте список внутренних сетей")?
            {
                ensure!(
                    item.as_str().is_some_and(|v| networks.contains(v)),
                    "Сеть не объявлена"
                );
            }
        }
        if let Some(v) = obj.remove("ports") {
            changes.push(json!({"service":name,"removed_ports":v}))
        }
        if obj.remove("container_name").is_some() {
            changes.push(json!({"service":name,"isolated_name":true}))
        }
        if let Some(build) = obj.remove("build") {
            let (context, file) = if let Some(s) = build.as_str() {
                (relative(s)?, "Dockerfile".into())
            } else if let Some(o) = build.as_object() {
                ensure!(
                    o.keys()
                        .all(|k| matches!(k.as_str(), "context" | "dockerfile")),
                    "Проверьте параметры сборки Compose"
                );
                (
                    relative(build["context"].as_str().unwrap_or("."))?,
                    safe_file(build["dockerfile"].as_str().unwrap_or("Dockerfile"))?.to_owned(),
                )
            } else {
                bail!("Проверьте build")
            };
            let id = format!("{}-{}:{}", cfg.runtime(), name.to_lowercase(), tag);
            builds.push((id.clone(), context, file));
            obj.insert("image".into(), json!(id));
        } else {
            ensure!(
                obj.get("image").and_then(Value::as_str).is_some_and(image),
                "Укажите статическое имя образа для {name}"
            );
        }
        obj.insert("security_opt".into(), json!(["no-new-privileges:true"]));
        obj.insert(
            "logging".into(),
            json!({"driver":"json-file","options":{"max-size":"10m","max-file":"3"}}),
        );
        if cfg.memory > 0 {
            obj.insert("mem_limit".into(), json!(format!("{}m", cfg.memory)));
        }
        if cfg.cpu > 0. {
            obj.insert("cpus".into(), json!(cfg.cpu));
        }
        if name == &cfg.service {
            if !cfg.restart.is_empty() {
                obj.insert("restart".into(), json!(cfg.restart));
            }
            if cfg.bind != 0 {
                obj.insert(
                    "ports".into(),
                    json!([format!("127.0.0.1:{}:{}", cfg.bind, cfg.port)]),
                );
            }
            if !cfg.env.is_empty() {
                let mut env = serde_json::Map::new();
                match obj.remove("environment") {
                    Some(Value::Object(o)) => env = o,
                    Some(Value::Array(rows)) => {
                        for row in rows {
                            let line = row.as_str().context("Некорректная переменная")?;
                            let (key, value) = line.split_once('=').unwrap_or((line, ""));
                            env.insert(key.into(), json!(value));
                        }
                    }
                    None => (),
                    _ => bail!("Некорректный environment"),
                }
                for (key, value) in &cfg.env {
                    env.insert(key.into(), json!(value.replace('$', "$$")));
                }
                obj.insert("environment".into(), Value::Object(env));
            }
        }
    }
    let mut model = json!({"services":services});
    for name in volumes {
        model["volumes"][&name] = json!({})
    }
    for name in networks {
        model["networks"][&name] = json!({})
    }
    Ok(Plan {
        model,
        changes,
        builds,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Config {
        serde_json::from_value(json!({"project":"api","instance":"prod","method":"compose","service":"web","source":"compose.yaml","port":8080})).unwrap()
    }
    #[test]
    fn compose_does_not_publish_local_ports_or_copy_host_mounts() {
        let src=b"services:\n  web:\n    image: nginx:alpine\n    ports: ['9000:80']\n  db:\n    image: redis:alpine\n    ports: ['6379:6379']\n    volumes: ['store:/data']\nvolumes:\n  store: {}";
        let cfg = config();
        let p = plan(src, &cfg, "new").unwrap();
        assert_eq!(p.changes.len(), 2);
        for service in ["web", "db"] {
            assert!(p.model["services"][service].get("ports").is_none());
        }
        assert_eq!(p.model["services"]["db"]["volumes"][0], "store:/data");
        let p = plan(src, &Config { bind: 18880, ..cfg }, "new").unwrap();
        assert_eq!(
            p.model["services"]["web"]["ports"],
            json!(["127.0.0.1:18880:8080"])
        );
        assert!(p.model["services"]["db"].get("ports").is_none());
    }
    #[test]
    fn instance_restart_policy_is_applied_and_named_volumes_are_isolated() {
        let cfg = Config {
            restart: "on-failure".into(),
            memory: 96,
            cpu: 0.25,
            env: [("PRICE".into(), "x$HOME".into())].into(),
            ..config()
        };
        let src = b"services:\n  web:\n    build: {context: ./site, dockerfile: Dockerfile.app}\n    restart: always\n    environment: [LOG=on]\n    volumes: [store:/data]\n  db:\n    image: redis:alpine\nvolumes:\n  store: {}";
        let plan = plan(src, &cfg, "r1").unwrap();
        let web = &plan.model["services"]["web"];
        assert_eq!(plan.builds.len(), 1);
        assert_eq!(plan.builds[0].1, "site");
        assert_eq!(plan.builds[0].2, "Dockerfile.app");
        assert_eq!(web["restart"], "on-failure");
        assert_eq!(web["mem_limit"], "96m");
        assert_eq!(web["cpus"], 0.25);
        assert_eq!(web["environment"]["PRICE"], "x$$HOME");
        assert_eq!(web["environment"]["LOG"], "on");
        assert!(plan.model["services"]["db"].get("environment").is_none());
        assert_eq!(plan.model["volumes"]["store"], json!({}));
        assert_eq!(web["volumes"][0], "store:/data");
    }
    #[test]
    fn compose_rejects_host_privileges_before_running_docker() {
        for line in [
            "privileged: true",
            "network_mode: host",
            "pid: host",
            "volumes: ['/etc:/host']",
            "extends: base",
            "env_file: /etc/env",
            "build: ../project",
        ] {
            let yaml = format!("services:\n  web:\n    image: nginx\n    {line}\n");
            assert!(plan(yaml.as_bytes(), &config(), "test").is_err(), "{line}")
        }
    }
}
