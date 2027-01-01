//! Replacement is prepared on the executor. The hub holds only an opaque
//! ticket and a description of the affected instances. Never change live
//! credentials to test a candidate.
use super::*;
use crate::{
    deploy::{Deployment, Method},
    runtime,
    util::digest,
};

#[derive(Serialize, Deserialize)]
struct Pending {
    expires: i64,
    candidate: Credential,
    previous: String,
    bindings: BTreeMap<String, String>,
    probe: String,
    verified: Option<Uuid>,
    attempt: Uuid,
}
fn pending_path(root: &Path, ticket: Uuid) -> PathBuf {
    dir(root, true).join(format!("rotate-{ticket}"))
}
fn load_pending(path: &Path) -> Result<Pending> {
    Ok(serde_json::from_slice(&runtime::read_limited(
        path,
        512 * 1024,
    )?)?)
}
pub(super) fn expire(root: &Path, project: Option<&str>) -> Result<()> {
    let folder = dir(root, true);
    if !folder.try_exists()? {
        return Ok(());
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || !entry.file_name().to_string_lossy().starts_with("rotate-")
        {
            continue;
        }
        let path = entry.path();
        if let Ok(p) = load_pending(&path)
            && (p.expires <= now()
                || project.is_some_and(|v| !v.is_empty() && p.candidate.project == v))
        {
            let _ = fs::remove_file(path);
        }
    }
    Ok(())
}
fn store(path: &Path, p: &Pending) -> Result<()> {
    let bytes = serde_json::to_vec(p)?;
    ensure!(
        bytes.len() <= 512 * 1024,
        crate::language::Msg("server.apps.targets")
    );
    write_atomic(path, bytes, 0o600)
}

fn bindings(root: &Path, id: &str) -> Result<BTreeMap<String, String>> {
    let mut list = BTreeMap::new();
    runtime::visit_active(root, |item| {
        let links = &item.config.connections;
        if links.git == id || links.registries.values().any(|v| v == id) {
            list.insert(item.config.id(), item.fingerprint()?);
        }
        Ok(())
    })?;
    Ok(list)
}
fn fingerprint(item: &Credential) -> Result<String> {
    Ok(digest(serde_json::to_vec(item)?))
}
fn unchanged(root: &Path, p: &Pending) -> Result<()> {
    let id = &p.candidate.id;
    ensure!(
        p.expires > now()
            && fingerprint(&read(root, id)?)? == p.previous
            && bindings(root, id)? == p.bindings,
        crate::language::Msg("server.apps.access_changed")
    );
    Ok(())
}

// Only an unchanged file from the installed release may provide additional
// registry targets. In particular, never use a newly edited Dockerfile to
// decide where to present the proposed credential.
fn checked_bases(dir: &Path, file: &str, expected: Option<&String>) -> Result<Vec<String>> {
    let stamp = expected.ok_or(crate::language::Msg("server.apps.build_missing"))?;
    let input = runtime::deploy_review::build_input(dir, file)?;
    ensure!(
        &input.stamp == stamp,
        crate::language::Msg("server.apps.build_changed")
    );
    Ok(registry::bases(&input.recipe))
}

async fn check(root: &Path, c: &Credential, app: Option<&Deployment>, probe: &str) -> Result<()> {
    if c.kind == "git" {
        if let Some(item) = app {
            let cfg = &item.config;
            ensure!(
                cfg.connections.git == c.id && c.matches(&cfg.project, "git", &cfg.repo),
                crate::language::Msg("server.apps.git_destination")
            );
            runtime::check_reference(&cfg.repo, &cfg.branch, Some(c)).await?;
        } else if c.target == c.base && c.provider != "other" && !c.provider.is_empty() {
            git::repositories(c, "", 1, true).await?;
        } else {
            let repo = if c.target == c.base { probe } else { &c.target };
            ensure!(
                !repo.is_empty() && c.matches(&c.project, "git", repo),
                crate::language::Msg("server.apps.repository")
            );
            runtime::check_reference(repo, "", Some(c)).await?;
        }
    } else {
        let images = if let Some(item) = app {
            let cfg = &item.config;
            ensure!(
                cfg.connections.registries.get(&c.target) == Some(&c.id)
                    && c.matches(&cfg.project, "registry", &c.target),
                crate::language::Msg("server.apps.registry_destination")
            );
            match cfg.method {
                Method::Docker if cfg.repo.is_empty() => vec![cfg.source.clone()],
                Method::Docker => {
                    let file = if cfg.source.is_empty() {
                        "Dockerfile"
                    } else {
                        &cfg.source
                    };
                    checked_bases(
                        &runtime::working_dir(item)?,
                        file,
                        item.runtime.build_inputs.get("Dockerfile"),
                    )?
                    .into_iter()
                    .filter(|s| registry::host(s) == c.target)
                    .collect()
                }
                Method::Compose => {
                    let bytes = runtime::frozen_compose(root, item)?;
                    let plan = crate::compose::plan(&bytes, cfg, "preview")?;
                    let mut selected = std::collections::BTreeSet::new();
                    for (name, service) in plan.model["services"]
                        .as_object()
                        .ok_or(crate::language::Msg("server.ops.compose_services"))?
                    {
                        let image = text(service, "image")?;
                        if let Some((_, dir, file)) =
                            plan.builds.iter().find(|(target, _, _)| target == image)
                        {
                            let path = runtime::compose_path(item)?;
                            let context = runtime::inside(
                                path.parent()
                                    .ok_or(crate::language::Msg("server.deploy.folder"))?,
                                dir,
                            )?;
                            selected.extend(checked_bases(
                                &context,
                                file,
                                item.runtime.build_inputs.get(name),
                            )?);
                        } else {
                            selected.insert(image.to_owned());
                        }
                    }
                    selected
                        .into_iter()
                        .filter(|s| registry::host(s) == c.target)
                        .collect()
                }
                _ => bail!(crate::language::Msg("server.apps.image")),
            }
        } else {
            vec![probe.to_owned()]
        };
        registry::verify_candidate(c, &images).await?;
    }
    Ok(())
}

async fn prepare(root: &Path, data: &Value) -> Result<Value> {
    let id = text(data, "replace")?;
    let old = read(root, id)?;
    let previous = fingerprint(&old)?;
    let proposed = candidate(root, data).await?;
    ensure!(
        serde_json::to_vec(&proposed)?.len() <= 128 * 1024,
        crate::language::Msg("server.apps.connection_size")
    );
    let _guard = runtime::lock(root)?;
    let uses = bindings(root, id)?;
    ensure!(
        data["expected_instances"] == json!(uses.keys().collect::<Vec<_>>())
            && fingerprint(&read(root, id)?)? == previous,
        crate::language::Msg("server.apps.targets_changed")
    );
    let ticket = Uuid::new_v4();
    let mut expires = now() + 900;
    if proposed.expires > 0 {
        expires = expires.min(proposed.expires);
    }
    let probe = field(data, "probe");
    ensure!(
        probe.len() <= 1024,
        crate::language::Msg("server.apps.target_length")
    );
    let p = Pending {
        candidate: proposed,
        expires,
        previous,
        bindings: uses,
        probe: probe.to_owned(),
        verified: None,
        attempt: Uuid::new_v4(),
    };
    secure_folder(root, true)?;
    expire(root, None)?;
    let path = pending_path(root, ticket);
    store(&path, &p)?;
    Ok(json!({"ticket":ticket,"expires":expires,"public_key":p.candidate.public_key}))
}

pub(super) async fn run(root: &Path, action: &str, data: &Value) -> Result<Value> {
    if action == "prepare-replacement" {
        return prepare(root, data).await;
    }
    let id = text(data, "id")?;
    check_id(id)?;
    ensure!(
        !id.starts_with("once-"),
        crate::language::Msg("server.apps.single")
    );
    if action == "usage" {
        let _guard = runtime::lock_raw(root)?;
        let uses = bindings(root, id)?;
        if !path(root, id)?.try_exists()? {
            ensure!(
                uses.is_empty(),
                crate::language::Msg("server.apps.missing_saved")
            );
            return Ok(json!({"found":false}));
        }
        let entry = read(root, id)?;
        return Ok(
            json!({"found":true,"entry":entry.description(),"instances":uses.keys().collect::<Vec<_>>() }),
        );
    }
    let ticket = Uuid::parse_str(text(data, "ticket")?)?;
    let file = pending_path(root, ticket);
    let mut staged = {
        let _guard = runtime::lock(root)?;
        let mut p = load_pending(&file)
            .map_err(|e| crate::language::Msg("server.apps.restart").because(e))?;
        ensure!(
            p.candidate.id == id,
            crate::language::Msg("server.apps.connection")
        );
        if action == "cancel-replacement" {
            fs::remove_file(file)?;
            return Ok(json!({"cancelled":true}));
        }
        unchanged(root, &p)?;
        if action == "switch-replacement" {
            ensure!(
                data["confirm"] == true
                    && p.verified.is_some_and(|v| data["proof"] == v.to_string()),
                crate::language::Msg("server.apps.confirm")
            );
            secure_folder(root, false)?;
            write_atomic(&path(root, id)?, serde_json::to_vec(&p.candidate)?, 0o600)?;
            let _ = fs::remove_file(file);
            return Ok(p.candidate.description());
        }
        ensure!(
            action == "verify-replacement",
            crate::language::Msg("server.apps.step")
        );
        p.verified = None;
        p.attempt = Uuid::new_v4();
        store(&file, &p)?;
        p
    };
    let mut rows = Vec::new();
    let mut ok = true;
    let cases = staged.bindings.keys().map(String::as_str).map(Some);
    for instance in cases.chain(staged.bindings.is_empty().then_some(None)) {
        let app = instance.map(|key| runtime::active(root, key)).transpose()?;
        let verified = check(root, &staged.candidate, app.as_ref(), &staged.probe).await;
        let status = match verified {
            Ok(()) => "verified",
            Err(e) => {
                ok = false;
                if e.is::<tokio::time::error::Elapsed>()
                    || e.is::<std::io::Error>()
                    || e.chain()
                        .filter_map(|v| v.downcast_ref::<reqwest::Error>())
                        .any(|e| e.is_timeout() || e.is_connect())
                {
                    "unknown"
                } else {
                    "denied"
                }
            }
        };
        rows.push(json!({"id":instance,"status":status}));
    }
    let _guard = runtime::lock(root)?;
    unchanged(root, &staged)?;
    ensure!(
        load_pending(&file).is_ok_and(|v| v.attempt == staged.attempt),
        crate::language::Msg("server.apps.cancelled")
    );
    if ok {
        staged.verified = Some(Uuid::new_v4());
        store(&file, &staged)?;
    }
    Ok(json!({"items":rows,"proof":staged.verified}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_targets_are_only_read_from_a_matching_build() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let file = "Dockerfile";
        fs::write(root.join(file), "FROM registry.example.test/team/base:v1\n")?;
        assert!(checked_bases(root, file, None).is_err());
        let receipt = runtime::deploy_review::build_input(root, file)?.stamp;
        assert_eq!(
            checked_bases(root, file, Some(&receipt))?,
            ["registry.example.test/team/base:v1"]
        );
        fs::write(root.join(file), "FROM registry.example.test/other/app:v2\n")?;
        assert!(checked_bases(root, file, Some(&receipt)).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn rotation_expires_cancels_and_checks_current_bindings_and_old_identity() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let mut cfg = json!({"kind":"registry","scope":"project","project":"app",
            "target":"registry.example.test","login":"reader","secret":"test-password"});
        let original = save(root, &cfg).await?;
        let id = text(&original, "id")?;
        cfg["replace"] = json!(id);
        cfg["secret"] = json!("new-test-password");
        cfg["expected_instances"] = json!(["app:prod"]);
        assert!(prepare(root, &cfg).await.is_err());
        cfg["expected_instances"] = json!([]);
        let stage = prepare(root, &cfg).await?;
        assert!(!stage.to_string().contains("password"));
        let mut request = json!({"ticket":stage["ticket"],"id":id,"confirm":true});
        assert!(run(root, "switch-replacement", &request).await.is_err());
        let response = run(root, "verify-replacement", &request).await?;
        assert_eq!(response["items"][0]["status"], "denied");
        assert!(response["proof"].is_null() && !response.to_string().contains("password"));
        run(root, "cancel-replacement", &request).await?;
        assert!(run(root, "verify-replacement", &request).await.is_err());
        let stage = prepare(root, &cfg).await?;
        request["ticket"] = stage["ticket"].clone();
        let dst = pending_path(root, Uuid::parse_str(text(&stage, "ticket")?)?);
        let mut pending = load_pending(&dst)?;
        let proof = Uuid::new_v4();
        pending.verified = Some(proof);
        store(&dst, &pending)?;
        request["proof"] = json!(Uuid::new_v4());
        assert!(run(root, "switch-replacement", &request).await.is_err());
        request["proof"] = json!(proof);
        let instance = runtime::state_dir(root, "app:prod");
        fs::create_dir_all(&instance)?;
        let manifest = instance.join("active.json");
        fs::write(
            &manifest,
            serde_json::to_vec(&json!({"config":{
            "project":"app","instance":"prod","method":"docker","source":"registry.example.test/base:v1",
            "connections":{"registries":{"registry.example.test":id}}},
            "runtime":{"release":"a".repeat(32),"running":true,"changed":1,"revision":"","targets":["docker:web"]}}))?,
        )?;
        let usage = run(root, "usage", &request).await?;
        assert_eq!(usage["instances"], json!(["app:prod"]));
        assert!(run(root, "switch-replacement", &request).await.is_err());
        fs::remove_file(manifest)?;
        assert_eq!(read(root, id)?.secret, "test-password");
        let mut current = read(root, id)?;
        current.secret = "parallel-test-password".to_owned();
        write_atomic(&path(root, id)?, serde_json::to_vec(&current)?, 0o600)?;
        assert!(run(root, "switch-replacement", &request).await.is_err());
        pending.previous = fingerprint(&current)?;
        pending.expires = now() - 1;
        store(&dst, &pending)?;
        assert!(run(root, "switch-replacement", &request).await.is_err());
        expire(root, None)?;
        assert!(!dst.exists());
        assert_eq!(read(root, id)?.secret, "parallel-test-password");
        Ok(())
    }
}
