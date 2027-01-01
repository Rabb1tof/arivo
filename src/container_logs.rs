//! Rotation is part of an immutable deployment. An inspection never reads a
//! Docker log path, configuration map, environment variable or log contents.
use super::{docker, recovery};
use crate::{broker, deploy::Method, runtime};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rotation {
    pub size_mib: u16,
    pub files: u8,
}

impl Default for Rotation {
    fn default() -> Self {
        Self {
            size_mib: 10,
            files: 3,
        }
    }
}

impl Rotation {
    pub fn validate(self) -> Result<()> {
        ensure!(
            (1..=1024).contains(&self.size_mib) && (1..=100).contains(&self.files),
            crate::language::Msg("server.ops.docker_log_limits")
        );
        Ok(())
    }

    // Frozen v1 deployment review value. A translated label never changes the digest.
    pub fn summary(self) -> String {
        format!("json-file · {} МиБ × {}", self.size_mib, self.files)
    }
}

fn bytes(raw: &str) -> Option<u64> {
    let (number, factor) = match raw.as_bytes().last()?.to_ascii_lowercase() {
        b'k' => (&raw[..raw.len() - 1], 1024),
        b'm' => (&raw[..raw.len() - 1], 1024 * 1024),
        b'g' => (&raw[..raw.len() - 1], 1024 * 1024 * 1024),
        _ => (raw, 1),
    };
    if number.len() > 16 || !number.bytes().all(|n| n.is_ascii_digit()) {
        return None;
    }
    let size = number.parse::<u64>().ok()?.checked_mul(factor)?;
    (size > 0 && size <= (1 << 50)).then_some(size)
}

fn count(value: &str) -> Option<u32> {
    if value.len() > 5 || !value.bytes().all(|n| n.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|n| (1..=10_000).contains(n))
}

// No forwarding endpoints, environment/label selectors or templated tags.
// Explicit valid Compose values win; fill only missing rotation limits.
pub(crate) fn compose(explicit: Option<&Value>, limits: Rotation) -> Result<Value> {
    limits.validate()?;
    let mut model = json!({"driver":"json-file","options":{
        "max-size":format!("{}m",limits.size_mib),"max-file":limits.files.to_string()
    }});
    let Some(custom) = explicit else {
        return Ok(model);
    };
    let valid = crate::language::Msg("server.storage.logging");
    let fields = custom.as_object().ok_or(valid)?;
    ensure!(
        fields
            .keys()
            .all(|key| matches!(key.as_str(), "driver" | "options")),
        valid
    );
    if let Some(driver) = fields.get("driver") {
        ensure!(
            matches!(driver.as_str(), Some("json-file" | "local")),
            valid
        );
        model["driver"] = driver.clone();
    }
    if let Some(spec) = fields.get("options") {
        for (k, v) in spec.as_object().ok_or(valid)? {
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Number(_) | Value::Bool(_) => v.to_string(),
                _ => anyhow::bail!(valid),
            };
            match k.as_str() {
                "max-size" => ensure!(
                    bytes(&text).is_some_and(|n| (1024..=1024 * 1024 * 1024).contains(&n)),
                    crate::language::Msg("server.ops.max_size")
                ),
                "max-file" => ensure!(
                    count(&text).is_some_and(|n| n <= 100),
                    crate::language::Msg("server.ops.max_file")
                ),
                "compress" => ensure!(
                    matches!(text.as_str(), "true" | "false"),
                    crate::language::Msg("server.ops.compress")
                ),
                _ => anyhow::bail!(valid),
            }
            model["options"][k] = Value::String(text);
        }
    }
    ensure!(
        !(model["driver"] == "json-file"
            && model["options"]["compress"] == "true"
            && model["options"]["max-file"] == "1"),
        crate::language::Msg("server.ops.json_count")
    );
    Ok(model)
}

pub(crate) fn supported(version: &str) -> bool {
    semver::Version::parse(version)
        .is_ok_and(|v| v >= semver::Version::parse("0.18.0-rc.2").unwrap())
}

// A small format string is the only data we request from Docker. Never
// serialize LogConfig.Config itself: remote log sinks can contain credentials.
const FORMAT: &str = r#"[{{json .Id}},{{json .Name}},{{json .HostConfig.LogConfig.Type}},{{with .HostConfig.LogConfig.Config}}{{json (index . "max-size")}},{{json (index . "max-file")}}{{else}}"",""{{end}},{{with .Config.Labels}}{{json (index . "com.docker.compose.service")}},{{if index . "com.docker.compose.project"}}true{{else}}false{{end}}{{else}}"",false{{end}}]"#;

pub(crate) async fn inspect(root: &Path, target: &str, instance: Option<&str>) -> Result<Value> {
    let (kind, name) = broker::unit(target)?;
    ensure!(
        kind == "docker",
        crate::language::Msg("server.ops.container")
    );
    let result = broker::output(
        docker().args(["container", "inspect", "--format", FORMAT, "--", name]),
        8,
        2048,
    )
    .await
    .map_err(|_| anyhow::anyhow!(crate::language::Msg("server.ops.log_options")))?;
    let [id, actual, driver, size, files, service, stack]: [Value; 7] =
        serde_json::from_slice(&result)
            .map_err(|error| crate::language::Msg("server.ops.log_read").because(error))?;
    let id = id
        .as_str()
        .ok_or(crate::language::Msg("server.ops.docker_id"))?;
    ensure!(
        actual.as_str().and_then(|v| v.strip_prefix('/')) == Some(name)
            && id.len() == 64
            && id.bytes().all(|b| b.is_ascii_hexdigit()),
        crate::language::Msg("server.ops.docker_confirm")
    );
    let source = if let Some(app) = instance {
        let _hold = runtime::lock(root)?;
        let mut item = runtime::active(root, app)?;
        ensure!(
            !item.runtime.publication_pending
                && item.runtime.recovery.is_empty()
                && item.runtime.targets.iter().any(|t| t == target),
            crate::language::Msg("server.ops.verify_instance")
        );
        let live = recovery::inspect(root, &mut item).await?;
        ensure!(
            live.ids.iter().any(|v| v == id) && item.runtime.targets.iter().any(|t| t == target),
            crate::language::Msg("server.ops.refresh_list")
        );
        if item.config.method == Method::Compose {
            let source = runtime::frozen_compose(root, &item)?;
            let plan = crate::compose::plan(&source, &item.config, "review")?;
            let service = service
                .as_str()
                .ok_or(crate::language::Msg("server.ops.compose_service"))?;
            ensure!(
                plan.model["services"].get(service).is_some(),
                crate::language::Msg("server.ops.verify_compose")
            );
            if plan.declared_logs.contains(service) {
                "compose"
            } else {
                "arivo"
            }
        } else {
            "arivo"
        }
    } else if name.starts_with("arivo-") {
        "unverified"
    } else if stack == true {
        "external-compose"
    } else {
        "external"
    };
    let driver = match driver.as_str().unwrap_or_default() {
        value @ ("json-file" | "local" | "journald" | "none" | "syslog" | "fluentd" | "gelf"
        | "awslogs" | "splunk" | "gcplogs" | "etwlogs") => value,
        _ => "other",
    };
    let rotating = matches!(driver, "json-file" | "local");
    Ok(
        json!({"id":target,"driver":driver,"source":source,"instance":instance,
            "size_bytes":if rotating{size.as_str().and_then(bytes)}else{None},
            "files":if rotating{files.as_str().and_then(count)}else{None}
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        deploy::{Config, Deployment, Runtime},
        runtime::lifecycle_tests::SANDBOX,
    };
    use std::fs;

    #[test]
    fn compose_rotation_preserves_safe_overrides_and_uses_arivo_otherwise() -> Result<()> {
        let limits = Rotation {
            size_mib: 7,
            files: 5,
        };
        assert_eq!(
            compose(None, Rotation::default())?,
            json!({"driver":"json-file","options":{"max-size":"10m","max-file":"3"}})
        );
        assert_eq!(
            compose(
                Some(&json!({"driver":"local","options":{"max-file":4,"compress":false}})),
                limits
            )?,
            json!({"driver":"local","options":{"max-size":"7m","max-file":"4","compress":"false"}})
        );
        for value in [
            json!({"driver":"fluentd"}),
            json!({"driver":"json-file","sink":"ignored"}),
            json!({"options":{"env":"PRIVATE"}}),
            json!({"options":{"max-size":"-1"}}),
            json!({"options":{"max-size":"2g"}}),
            json!({"options":{"max-size":"1M; echo"}}),
            json!({"options":{"max-file":"0"}}),
            json!({"options":{"max-file":"101"}}),
            json!({"options":{"max-file":"1","compress":"true"}}),
            json!({"options":{"compress":"hello"}}),
            json!({"options":{"max-size":"${SIZE}"}}),
        ] {
            assert!(compose(Some(&value), limits).is_err());
        }
        let mut cfg: Config = serde_json::from_value(
            json!({"project":"foo","instance":"prod","method":"compose","service":"web","source":"app.yaml"}),
        )?;
        let source=b"services:\n  web:\n    image: site:stable\n  helper:\n    image: helper:latest\n    logging:\n      driver: local\n      options:\n        max-size: 4m\n        max-file: '2'\n";
        let old = Deployment {
            config: cfg.clone(),
            runtime: Runtime::default(),
        };
        assert!(json!(old.config).get("log_rotation").is_none());
        let before = old.config_version();
        cfg.log_rotation = Some(limits);
        let mut next = old.clone();
        next.config = cfg.clone();
        assert_ne!(before, next.config_version());
        assert_ne!(old.fingerprint()?, next.fingerprint()?);
        let plan = crate::compose::plan(source, &cfg, "preview")?;
        assert_eq!(
            plan.model["services"]["web"]["logging"],
            compose(None, limits)?
        );
        assert_eq!(
            plan.model["services"]["helper"]["logging"],
            json!({"driver":"local","options":{"max-size":"4m","max-file":"2"}})
        );
        assert_eq!(plan.declared_logs.len(), 1);
        assert!(plan.declared_logs.contains("helper"));
        cfg.method = Method::Systemd;
        cfg.start = "program".into();
        assert!(cfg.validate().is_err());
        for v in ["0.17.3", "0.18.0-rc.1", "unknown"] {
            assert!(!supported(v));
        }
        for v in ["0.18.0-rc.2", "0.18.0", "0.18.1", "0.19.0-rc.1"] {
            assert!(supported(v));
        }
        Ok(())
    }

    #[tokio::test]
    async fn inspection_is_bounded_and_never_exposes_unrelated_driver_settings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::write(
            root.join("docker.sh"),
            r#"set -eu
cd "$FIXTURE"
[ "$1 $2 $3" = "container inspect --format" ] && [ "$5" = "--" ] && [ "$6" = "external" ] || exit 2
echo "$4" >> calls
cat response
"#,
        )?;
        SANDBOX
            .scope(root.into(), async {
                let target = "docker:external";
                assert!(inspect(root, "docker:--privileged", None).await.is_err());
                assert!(inspect(root, "systemd:web.service", None).await.is_err());
                assert!(!root.join("calls").exists());
                for (driver, size, files, stack) in [
                    ("json-file", "7m", "4", false),
                    ("local", "2048k", "5", true),
                    ("json-file", "", "", false),
                    ("journald", "99m", "20", true),
                    ("custom-secret", "secret", "secret", false),
                ] {
                    // An absent map key is JSON null on current Docker CLIs.
                    let row = json!([
                        "b".repeat(64),
                        "/external",
                        driver,
                        size,
                        files,
                        null,
                        stack
                    ]);
                    fs::write(root.join("response"), row.to_string())?;
                    let view = inspect(root, target, None).await?;
                    assert_eq!(
                        view["source"],
                        if stack {
                            "external-compose"
                        } else {
                            "external"
                        }
                    );
                    assert!(!view.to_string().contains("secret"));
                    if driver == "custom-secret" {
                        assert_eq!(view["driver"], "other");
                    }
                    if size == "7m" || size == "2048k" {
                        assert_eq!(
                            view["size_bytes"],
                            if size == "7m" {
                                7 * 1024 * 1024
                            } else {
                                2 * 1024 * 1024
                            }
                        );
                        assert_eq!(view["files"], files.parse::<u32>()?);
                    } else {
                        assert!(view["files"].is_null() && view["size_bytes"].is_null());
                    }
                }
                fs::write(
                    root.join("response"),
                    json!([
                        "a".repeat(64),
                        "/replacement",
                        "local",
                        "5m",
                        "2",
                        "",
                        false
                    ])
                    .to_string(),
                )?;
                assert!(inspect(root, target, None).await.is_err());
                let commands = fs::read_to_string(root.join("calls"))?;
                for forbidden in [
                    "Env",
                    "LogPath",
                    "json .HostConfig.LogConfig.Config",
                    "json .Config.Labels",
                ] {
                    assert!(!commands.contains(forbidden));
                }
                Ok::<_, anyhow::Error>(())
            })
            .await
    }
}
