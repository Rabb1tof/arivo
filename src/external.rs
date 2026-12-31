//! Explicit grants for services not deployed by Arivo. Container changes
//! operate on a reviewed Docker ID, never on a path or command from a label.
use crate::{
    broker::{output, program, restart_target},
    runtime,
    util::{digest, docker_name, ident, write_atomic},
    versions::{Image, docker, field, inspect},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Grant,
    Revoke,
    Start,
    Stop,
    Restart,
    Check,
    Update,
}

fn path(root: &Path, target: &str) -> PathBuf {
    root.join("management").join(digest(target))
}
pub fn granted(root: &Path, target: &str, identity: &str) -> bool {
    !identity.is_empty() && fs::read_to_string(path(root, target)).is_ok_and(|s| s == identity)
}
fn grant(root: &Path, target: &str, identity: &str) -> Result<()> {
    fs::create_dir_all(root.join("management"))?;
    write_atomic(&path(root, target), identity, 0o600)
}

fn container_id(id: &str) -> Result<&str> {
    ensure!(
        id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        crate::language::Msg("server.ops.container_identity")
    );
    Ok(id)
}
pub(crate) async fn find(name: &str) -> Result<Value> {
    let item = inspect("container", docker_name(name)?)
        .await
        .map_err(|error| crate::language::Msg("server.ops.container_gone").because(error))?;
    ensure!(
        field(&item, "Name").strip_prefix('/') == Some(name),
        crate::language::Msg("server.ops.renamed")
    );
    container_id(field(&item, "Id"))?;
    let labels = &item["Config"]["Labels"];
    ensure!(
        labels["io.arivo.instance"].is_null() && labels["io.arivo.panel.owner"].is_null(),
        crate::language::Msg("server.ops.project")
    );
    Ok(item)
}
pub(crate) fn allowed(root: &Path, item: &Value) -> Result<()> {
    let name = field(item, "Name").trim_start_matches('/');
    let target = format!("docker:{name}");
    restart_target(&target)?;
    ensure!(
        granted(root, &target, field(item, "Id")),
        crate::language::Text {
            key: "server.checks.grant",
            args: serde_json::json!({"name": name.to_string()})
        }
    );
    Ok(())
}

pub async fn execute(
    root: &Path,
    target: &str,
    op: Operation,
    project: bool,
    check: Option<&str>,
    expected: Option<&crate::docker_inventory::Expected>,
) -> Result<Value> {
    let (kind, name) = if op == Operation::Revoke {
        crate::broker::unit(target)?
    } else {
        restart_target(target)?
    };
    let _guard = runtime::lock(root)?;
    if op == Operation::Revoke {
        if kind == "docker"
            && let Some(expected) = expected
        {
            expected.verify(&find(name).await?)?;
        }
        crate::bindings::park(root, target).await?;
        let file = path(root, target);
        if file.exists() {
            fs::remove_file(file)?;
        }
        return Ok(json!(true));
    }
    if kind == "systemd" {
        crate::systemd::check_target(name).await?;
    }
    let container = if kind == "docker" {
        let item = find(name).await?;
        expected
            .ok_or(crate::language::Msg("server.ops.refresh_docker"))?
            .verify(&item)?;
        ensure!(
            crate::docker_inventory::permits(field(&item["State"], "Status"), op),
            crate::language::Msg("server.ops.state_action")
        );
        Some(item)
    } else {
        None
    };
    let identity = container.as_ref().map(|c| field(c, "Id")).unwrap_or(target);
    if op == Operation::Grant {
        if !granted(root, target, identity) {
            crate::bindings::park(root, target).await?;
        }
        grant(root, target, identity)?;
        return Ok(json!(true));
    }
    ensure!(
        granted(root, target, identity),
        crate::language::Msg("server.ops.grant")
    );
    let verb = match op {
        Operation::Start => "start",
        Operation::Stop => "stop",
        Operation::Restart => "restart",
        Operation::Check | Operation::Update => {
            let selected = container.ok_or(crate::language::Msg("server.ops.docker_only"))?;
            return update(root, selected, project, op, check).await;
        }
        _ => bail!(crate::language::Msg("server.ops.invalid_action")),
    };
    ensure!(!project, crate::language::Msg("server.ops.single"));
    if let Some(item) = &container {
        ensure!(
            op == Operation::Start || item["HostConfig"]["AutoRemove"] != true,
            crate::language::Msg("server.ops.auto_remove")
        );
        docker(&[verb, identity], 90)
            .await
            .map_err(|error| crate::language::Msg("server.ops.docker_action").because(error))?;
    } else {
        output(
            program("/usr/bin/systemctl").args([verb, "--", name]),
            95,
            4096,
        )
        .await
        .map_err(|error| crate::language::Msg("server.ops.unit_action").because(error))?;
    }
    Ok(json!({"ok":true}))
}

async fn members(root: &Path, selected: Value, project: bool) -> Result<Vec<Value>> {
    if !project {
        return Ok(vec![selected]);
    }
    let stack = field(&selected["Config"]["Labels"], "com.docker.compose.project");
    ensure!(
        !stack.is_empty(),
        crate::language::Msg("server.ops.not_compose")
    );
    let filter = format!("label=com.docker.compose.project={}", ident(stack)?);
    let list = docker(
        &["ps", "--all", "--filter", &filter, "--format", "{{.Names}}"],
        12,
    )
    .await?;
    ensure!(
        (1..=64).contains(&list.lines().count()),
        crate::language::Msg("server.ops.check_components")
    );
    let mut group = Vec::new();
    for name in list.lines() {
        let c = find(name).await?;
        ensure!(
            field(&c["Config"]["Labels"], "com.docker.compose.project") == stack,
            crate::language::Msg("server.ops.components_changed")
        );
        allowed(root, &c)?;
        group.push(c);
    }
    ensure!(
        group.iter().any(|v| v["Id"] == selected["Id"]),
        crate::language::Msg("server.ops.selected_changed")
    );
    group.sort_by(|a, b| field(a, "Name").cmp(field(b, "Name")));
    Ok(group)
}

async fn update(
    root: &Path,
    selected: Value,
    project: bool,
    op: Operation,
    check: Option<&str>,
) -> Result<Value> {
    let containers = members(root, selected, project).await?;
    let mut items = Vec::new();
    let mut scope = String::new();
    for c in &containers {
        let name = field(c, "Name").trim_start_matches('/');
        let image = field(&c["Config"], "Image");
        scope.push_str(field(c, "Id"));
        scope.push(if c["State"]["Running"] == true {
            '+'
        } else {
            '-'
        });
        items.push(
            Image::check(
                name,
                image,
                field(c, "Image"),
                field(&c["ImageManifestDescriptor"], "digest"),
                false,
            )
            .await?,
        );
    }
    let summary = crate::versions::summary(&items, &scope);
    if op == Operation::Check {
        return Ok(summary);
    }
    ensure!(
        summary["available"] == true && Some(field(&summary, "check")) == check,
        crate::language::Msg("server.ops.versions_changed")
    );
    let mut changes = Vec::new();
    for (c, image) in containers
        .iter()
        .zip(items.iter())
        .filter(|(_, r)| r.available)
    {
        // With Docker's containerd store a retagged image may no longer be
        // addressable. Preserve the running command if defaults are unknown.
        let defaults = inspect("image", &image.current).await.unwrap_or_default();
        let config = configuration(c, &defaults)?;
        let expected = image.prepare().await?;
        changes.push(Change {
            old: field(c, "Id").into(),
            name: image.name.clone(),
            running: c["State"]["Running"] == true,
            config,
            expected,
            renamed: false,
            stopped: false,
            new_id: None,
        });
    }
    // Complete all checks and pulls before stopping a single service.
    for change in &changes {
        let live = find(&change.name).await?;
        allowed(root, &live)?;
        ensure!(
            live["Id"] == change.old && (live["State"]["Running"] == true) == change.running,
            crate::language::Msg("server.ops.container_retry")
        );
    }
    for i in 0..changes.len() {
        if let Err(error) = changes[i].apply(root).await {
            let mut ok = true;
            for change in changes[..=i].iter().rev() {
                if change.restore(root).await.is_err() {
                    ok = false;
                }
            }
            ensure!(ok, crate::language::Msg("server.ops.restore_incomplete"));
            bail!(crate::language::Text {
                key: "server.detail.containers",
                args: serde_json::json!({"error": crate::problem::detail(&error)})
            });
        }
    }
    let mut retained = Vec::new();
    for change in &changes {
        // Never use -v: data volumes, including anonymous volumes, are reused.
        if docker(&["rm", &change.old], 30).await.is_err() {
            retained.push(change.name.clone());
        }
    }
    Ok(json!({"updated":changes.len(),"retained":retained}))
}

fn configuration(c: &Value, old_image: &Value) -> Result<Value> {
    let mut body = c["Config"].clone();
    let mut host = c["HostConfig"].clone();
    let mode = field(&host, "NetworkMode");
    ensure!(
        body.is_object()
            && host.is_object()
            && host["AutoRemove"] != true
            && host["Privileged"] != true
            && !mode.starts_with("container:")
            && host["PidMode"] != "host"
            && host["IpcMode"] != "host"
            && c["State"]["Paused"] != true
            && c["State"]["Restarting"] != true
            && c["Config"]["Labels"]["com.docker.swarm.service.id"].is_null(),
        crate::language::Msg("server.ops.original_method")
    );
    // Inherit image defaults from the new version, keep the owner's overrides.
    for key in [
        "Cmd",
        "Entrypoint",
        "Healthcheck",
        "WorkingDir",
        "User",
        "Shell",
    ] {
        if !body[key].is_null() && body[key] == old_image["Config"][key] {
            body.as_object_mut().unwrap().remove(key);
        }
    }
    if field(c, "Id").starts_with(field(&body, "Hostname")) {
        body["Hostname"] = json!("");
    }
    if let Some(mounts) = c["Mounts"].as_array() {
        for m in mounts {
            let dest = field(m, "Destination");
            ensure!(
                !matches!(
                    field(m, "Source"),
                    "/" | "/run" | "/var/run" | "/var/run/docker.sock" | "/run/docker.sock"
                ),
                crate::language::Msg("server.ops.system_mounts")
            );
            if m["Type"] != "volume" {
                continue;
            }
            let source = field(m, "Name");
            ensure!(
                !source.is_empty() && dest.starts_with('/'),
                crate::language::Msg("server.ops.volume_save")
            );
            let mut found = false;
            if let Some(binds) = host["Binds"].as_array_mut() {
                for bind in binds {
                    let v = bind
                        .as_str()
                        .ok_or(crate::language::Msg("server.ops.docker_mounts"))?;
                    if v == dest {
                        *bind = json!(format!("{source}:{dest}"));
                        found = true;
                    } else if v.split(':').nth(1) == Some(dest) {
                        found = true;
                    }
                }
            }
            if let Some(existing) = host["Mounts"]
                .as_array_mut()
                .and_then(|a| a.iter_mut().find(|x| x["Target"] == dest))
            {
                existing["Source"] = json!(source);
                found = true;
            }
            if !found {
                if host["Mounts"].is_null() {
                    host["Mounts"] = json!([]);
                }
                host["Mounts"]
                    .as_array_mut()
                    .ok_or(crate::language::Msg("server.ops.volumes"))?
                    .push(json!({
                        "Type":"volume","Source":source,"Target":dest,"ReadOnly":m["RW"]==false
                    }));
            }
        }
    }
    // Preserve the actual assigned ports, even for an originally dynamic bind.
    if let Some(bindings) = host["PortBindings"].as_object_mut() {
        for (port, binds) in bindings {
            if let Some(active) = c["NetworkSettings"]["Ports"][port].as_array()
                && let Some(entries) = binds.as_array_mut()
            {
                for (i, binding) in entries.iter_mut().enumerate() {
                    if matches!(field(binding, "HostPort"), "" | "0")
                        && let Some(known) = active.get(i)
                    {
                        binding["HostPort"] = known["HostPort"].clone();
                    }
                }
            }
        }
    }
    let mut networks = json!({});
    if let Some(all) = c["NetworkSettings"]["Networks"].as_object() {
        for (name, net) in all {
            let mut endpoint = json!({});
            for key in ["IPAMConfig", "Aliases", "Links", "DriverOpts", "GwPriority"] {
                if !net[key].is_null() {
                    endpoint[key] = net[key].clone();
                }
            }
            networks[name] = endpoint;
        }
    }
    body["NetworkingConfig"] = json!({"EndpointsConfig":networks});
    body["HostConfig"] = host;
    Ok(body)
}

struct Change {
    old: String,
    name: String,
    running: bool,
    config: Value,
    expected: String,
    renamed: bool,
    stopped: bool,
    new_id: Option<String>,
}
impl Change {
    async fn apply(&mut self, root: &Path) -> Result<()> {
        if self.running {
            docker(&["stop", &self.old], 90).await?;
            self.stopped = true;
        }
        let backup = format!("arivo-previous-{}", &self.old[..16]);
        docker(&["rename", &self.old, &backup], 12)
            .await
            .map_err(|error| crate::language::Msg("server.ops.save_previous").because(error))?;
        self.renamed = true;
        // Unix socket on the executor host only. No shell, env file or Docker
        // access in the HTTP process. Never include Docker's response in logs.
        let client = reqwest::Client::builder()
            .unix_socket("/var/run/docker.sock")
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(40))
            .build()?;
        let response = client
            .post("http://localhost/v1.44/containers/create")
            .query(&[("name", &self.name)])
            .json(&self.config)
            .send()
            .await
            .map_err(|error| crate::language::Msg("server.ops.docker_no_reply").because(error))?;
        ensure!(
            response.status() == reqwest::StatusCode::CREATED,
            crate::language::Msg("server.ops.docker_restore")
        );
        let body: Value = response.json().await?;
        let id = container_id(field(&body, "Id"))?;
        self.new_id = Some(id.into());
        let created = inspect("container", id).await?;
        ensure!(
            created["Image"] == self.expected,
            crate::language::Msg("server.ops.image_changed")
        );
        if self.running {
            docker(&["start", id], 90)
                .await
                .map_err(|error| crate::language::Msg("server.ops.start_failed").because(error))?;
            let mut ready = false;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let state = inspect("container", id).await?;
                ensure!(
                    state["State"]["Running"] == true && state["RestartCount"] == 0,
                    crate::language::Msg("server.ops.new_container")
                );
                match field(&state["State"]["Health"], "Status") {
                    "" | "healthy" => {
                        ready = true;
                        break;
                    }
                    "starting" => (),
                    _ => break,
                }
            }
            ensure!(ready, crate::language::Msg("server.ops.readiness"));
        }
        grant(root, &format!("docker:{}", self.name), id)?;
        Ok(())
    }
    async fn restore(&self, root: &Path) -> Result<()> {
        if let Some(id) = &self.new_id {
            docker(&["rm", "--force", id], 45).await?;
        }
        if self.renamed {
            docker(&["rename", &self.old, &self.name], 12).await?;
        }
        if self.stopped {
            docker(&["start", &self.old], 90).await?;
        }
        grant(root, &format!("docker:{}", self.name), &self.old)
    }
}
