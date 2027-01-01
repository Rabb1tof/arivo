//! Credentials belong to the executor on the chosen server. Project manifests
//! and the panel database contain opaque IDs only. One-time grants live in /run.
use crate::{
    broker::{output, program},
    deploy::{Config, check_repo},
    now,
    util::{field, text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[path = "git_access.rs"]
pub mod git;
#[path = "registries.rs"]
pub mod registry;
#[path = "connection_rotation.rs"]
mod rotation;

// Only report known error categories. Never pass remote stderr (which can
// contain credentials, tokens, private URLs or response bodies) to a caller.
pub async fn checked_output(
    cmd: &mut tokio::process::Command,
    seconds: u64,
    git: bool,
) -> Result<Vec<u8>> {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| crate::language::Msg("server.apps.tools").because(error))?;
    let mut out = child
        .stdout
        .take()
        .ok_or(crate::language::Msg("server.ops.output"))?
        .take(4 * 1024 * 1024 + 1);
    let mut err = child
        .stderr
        .take()
        .ok_or(crate::language::Msg("server.apps.error_pipe"))?
        .take(64 * 1024);
    let (mut bytes, mut errors) = (Vec::new(), Vec::new());
    let status = tokio::time::timeout(std::time::Duration::from_secs(seconds), async {
        let (_, _, status) = tokio::try_join!(
            out.read_to_end(&mut bytes),
            err.read_to_end(&mut errors),
            child.wait()
        )?;
        Ok::<_, std::io::Error>(status)
    })
    .await
    .map_err(|error| crate::language::Msg("server.apps.timeout").because(error))??;
    ensure!(
        bytes.len() <= 4 * 1024 * 1024,
        crate::language::Msg("server.apps.response")
    );
    if !status.success() {
        if git {
            bail!(git::message(&errors))
        }
        return Err(registry::failure(&errors));
    }
    Ok(bytes)
}

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Links {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub git: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub registries: BTreeMap<String, String>,
}

impl Links {
    pub fn is_empty(&self) -> bool {
        self.git.is_empty() && self.registries.is_empty()
    }
    pub fn validate(&self, cfg: &Config) -> Result<()> {
        ensure!(
            self.is_empty() || cfg.template.is_empty(),
            crate::language::Msg("server.apps.private")
        );
        if !self.git.is_empty() {
            ensure!(
                !cfg.repo.is_empty(),
                crate::language::Msg("server.apps.git_repo")
            );
            check_id(&self.git)?;
        }
        ensure!(
            self.registries.len() <= 16,
            crate::language::Msg("server.apps.registry_count")
        );
        for (host, id) in &self.registries {
            registry::check_host(host)?;
            check_id(id)?;
        }
        Ok(())
    }
    pub fn forget_once(&mut self) {
        if self.git.starts_with("once-") {
            self.git.clear()
        }
        self.registries.retain(|_, id| !id.starts_with("once-"));
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    id: String,
    kind: String,
    target: String,
    project: String,
    label: String,
    login: String,
    secret: String,
    known_host: String,
    public_key: String,
    ca: String,
    expires: i64,
    provider: String,
    base: String,
}

impl Credential {
    pub fn has_ca(&self) -> bool {
        !self.ca.is_empty()
    }
    fn description(&self) -> Value {
        json!({"id":self.id,"kind":self.kind,"target":self.target,
            "project":self.project,"label":self.label,"provider":self.provider,
            "public_key":self.public_key,"expires":self.expires,"base":self.base,
            "temporary": self.id.starts_with("once-"),"needs_host_key":self.target.starts_with("ssh:")&&self.known_host.is_empty()})
    }
    fn matches(&self, project: &str, kind: &str, target: &str) -> bool {
        if self.kind != kind || (!self.project.is_empty() && self.project != project) {
            return false;
        }
        if kind == "registry" {
            return self.target == target;
        }
        if self.project.is_empty() && !self.target.starts_with("ssh:") {
            // Shared credentials can only be used on their declared installation.
            return target.starts_with(&self.base);
        }
        self.target.strip_suffix(".git").unwrap_or(&self.target)
            == target.strip_suffix(".git").unwrap_or(target)
    }
}

fn check_id(id: &str) -> Result<()> {
    let v = id.strip_prefix("once-").unwrap_or(id);
    ensure!(
        v.len() == 36 && Uuid::try_parse(v).is_ok(),
        crate::language::Msg("server.apps.connection_id")
    );
    Ok(())
}

fn dir(root: &Path, temporary: bool) -> PathBuf {
    if !temporary {
        return root.join("connections");
    }
    if root == Path::new("/var/lib/arivo-executor") {
        PathBuf::from("/run/arivo-sources")
    } else {
        root.join("transient-connections")
    }
}

fn path(root: &Path, id: &str) -> Result<PathBuf> {
    check_id(id)?;
    Ok(dir(root, id.starts_with("once-")).join(id))
}

fn read(root: &Path, id: &str) -> Result<Credential> {
    let file = path(root, id)?;
    let bytes = crate::runtime::read_limited(&file, 128 * 1024)
        .map_err(|e| crate::language::Msg("server.apps.connection_missing").because(e))?;
    let item: Credential = serde_json::from_slice(&bytes)
        .map_err(|e| crate::language::Msg("server.apps.broken").because(e))?;
    ensure!(
        item.id == id,
        crate::language::Msg("server.apps.connection_id")
    );
    Ok(item)
}

pub fn resolve(
    root: &Path,
    id: &str,
    project: &str,
    kind: &str,
    target: &str,
) -> Result<Credential> {
    let item = read(root, id)?;
    ensure!(
        item.expires == 0 || item.expires > now(),
        crate::language::Msg("server.apps.expired")
    );
    ensure!(
        item.matches(project, kind, target),
        crate::language::Msg("server.apps.scope")
    );
    Ok(item)
}

pub fn git_for(root: &Path, id: &str, project: &str, repo: &str) -> Result<Option<Credential>> {
    check_repo(repo)?;
    if id.is_empty() {
        ensure!(
            !repo.starts_with("ssh:"),
            crate::language::Msg("server.apps.ssh")
        );
        return Ok(None);
    }
    let setup = resolve(root, id, project, "git", repo)?;
    ensure!(
        !repo.starts_with("ssh:") || !setup.known_host.is_empty(),
        crate::language::Msg("server.apps.git_host")
    );
    Ok(Some(setup))
}

fn files(root: &Path, temporary: bool) -> Result<Vec<Credential>> {
    let base = dir(root, temporary);
    if !base.try_exists()? {
        return Ok(vec![]);
    }
    let mut rows = Vec::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue };
        if check_id(id).is_ok()
            && id.starts_with("once-") == temporary
            && entry.file_type()?.is_file()
        {
            rows.push(read(root, id)?);
        }
    }
    rows.sort_by(|a, b| a.label.cmp(&b.label).then(a.id.cmp(&b.id)));
    Ok(rows)
}

pub fn purge(root: &Path, project: Option<&str>) -> Result<()> {
    rotation::expire(root, project)?;
    for temporary in [true, false] {
        if !temporary && project.is_none() {
            continue;
        }
        for item in files(root, temporary)? {
            if (temporary && item.expires <= now())
                || project.is_some_and(|p| !p.is_empty() && item.project == p)
            {
                revoke(root, &item.id)?;
            }
        }
    }
    Ok(())
}
fn revoke(root: &Path, id: &str) -> Result<()> {
    match fs::remove_file(path(root, id)?) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.into()),
        _ => Ok(()),
    }
}

// Release temporary grants even on an error path. Saved grants are independent
// of one launch and can be rotated or revoked separately.
pub struct Once(Vec<PathBuf>);
impl Once {
    pub fn take(root: &Path, cfg: &Config) -> Result<Self> {
        let mut files = vec![];
        let links = &cfg.connections;
        if links.git.starts_with("once-") {
            resolve(root, &links.git, &cfg.project, "git", &cfg.repo)?;
            files.push(path(root, &links.git)?);
        }
        for (host, id) in &links.registries {
            if id.starts_with("once-") {
                resolve(root, id, &cfg.project, "registry", host)?;
                files.push(path(root, id)?);
            }
        }
        Ok(Self(files))
    }
}
impl Drop for Once {
    fn drop(&mut self) {
        for file in &self.0 {
            if let Err(e) = fs::remove_file(file)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("Arivo: could not clear temporary access");
            }
        }
    }
}

fn validate_line(s: &str, limit: usize) -> bool {
    s.len() <= limit && !s.chars().any(|c| c.is_control())
}

async fn candidate(root: &Path, data: &Value) -> Result<Credential> {
    let scope = text(data, "scope")?;
    ensure!(
        matches!(scope, "once" | "project" | "server"),
        crate::language::Msg("server.apps.access_lifetime")
    );
    let temporary = scope == "once";
    let project = if scope == "server" {
        String::new()
    } else {
        let p = text(data, "project")?;
        ensure!(
            crate::deploy::slug(p),
            crate::language::Msg("server.apps.project")
        );
        p.to_owned()
    };
    let kind = text(data, "kind")?;
    let target = text(data, "target")?;
    let provider = field(data, "provider");
    let label = field(data, "label").trim();
    let login = field(data, "login").trim();
    let requested = field(data, "id");
    let rotate = field(data, "replace");
    let id = if !rotate.is_empty() {
        let old = read(root, rotate)?;
        ensure!(
            !temporary
                && !old.id.starts_with("once-")
                && old.kind == kind
                && old.target == target
                && old.project == project
                && old.base == field(data, "base"),
            crate::language::Msg("server.apps.address_change")
        );
        rotate.to_owned()
    } else {
        let number = if requested.is_empty() {
            Uuid::new_v4()
        } else {
            Uuid::try_parse(requested)?
        };
        ensure!(
            number.get_version_num() == 4,
            crate::language::Msg("server.apps.connection_id")
        );
        format!("{}{number}", if temporary { "once-" } else { "" })
    };
    let expires = data["expires"].as_i64().unwrap_or_default();
    ensure!(
        expires == 0 || expires > now(),
        crate::language::Msg("server.apps.already_expired")
    );
    let expires = if temporary {
        let ttl = now() + 900;
        if expires == 0 { ttl } else { expires.min(ttl) }
    } else {
        expires
    };
    ensure!(
        validate_line(login, 160)
            && !login.contains(':')
            && validate_line(label, 120)
            && validate_line(provider, 32),
        crate::language::Msg("server.apps.login")
    );
    let mut item = Credential {
        id,
        kind: kind.into(),
        target: target.into(),
        project,
        label: if label.is_empty() {
            target.into()
        } else {
            label.into()
        },
        login: login.into(),
        secret: field(data, "secret").to_owned(),
        known_host: field(data, "known_host").trim().into(),
        public_key: String::new(),
        ca: field(data, "ca").trim().into(),
        expires,
        provider: provider.into(),
        base: field(data, "base").into(),
    };
    match kind {
        "git" => {
            if !rotate.is_empty() {
                let old = read(root, rotate)?;
                ensure!(
                    old.provider == item.provider,
                    crate::language::Msg("server.apps.changed_provider")
                );
                if item.ca.is_empty() {
                    item.ca = old.ca;
                }
                if item.known_host.is_empty() {
                    item.known_host = old.known_host;
                }
            }
            git::validate(
                &mut item,
                data["generate"] == true,
                data["defer_host"] == true,
            )
            .await?
        }
        "registry" => {
            registry::check_host(target)?;
            if let Some(id) = data["gitlab_access"].as_str() {
                ensure!(
                    data["confirm_registry"] == true
                        && !item.project.is_empty()
                        && field(data, "secret").is_empty(),
                    crate::language::Msg("server.apps.gitlab_token")
                );
                let repo = text(data, "repo")?;
                let git = resolve(root, id, &item.project, "git", repo)?;
                let url = url::Url::parse(repo)?;
                let server = url
                    .host_str()
                    .ok_or(crate::language::Msg("server.apps.gitlab"))?;
                let registry = url::Url::parse(&format!("https://{target}"))?;
                let host = registry
                    .host_str()
                    .ok_or(crate::language::Msg("server.apps.registry"))?;
                ensure!(
                    git.provider == "gitlab"
                        && url.scheme() == "https"
                        && (host == server || host == format!("registry.{server}"))
                        && (!git.id.starts_with("once-") || temporary),
                    crate::language::Msg("server.apps.separate_registry")
                );
                item.login = git.login;
                item.secret = git.secret;
                if git.expires != 0 && (item.expires == 0 || git.expires < item.expires) {
                    item.expires = git.expires
                }
            }
            ensure!(
                !item.login.is_empty()
                    && !item.secret.is_empty()
                    && validate_line(&item.secret, 8192),
                crate::language::Msg("server.apps.registry_login")
            );
            ensure!(
                item.ca.is_empty() && item.known_host.is_empty() && item.base.is_empty(),
                crate::language::Msg("server.apps.registry_settings")
            );
        }
        _ => bail!(crate::language::Msg("server.apps.kind")),
    }
    if data["verify_account"] == true {
        ensure!(
            item.provider == "github"
                && item.target == "https://github.com/"
                && item.base == item.target
                && item.ca.is_empty()
                && item.project.is_empty(),
            crate::language::Msg("server.apps.github")
        );
        git::repositories(&item, "", 1, true).await?;
    }
    Ok(item)
}

fn secure_folder(root: &Path, temporary: bool) -> Result<PathBuf> {
    let folder = dir(root, temporary);
    if !folder.exists() {
        match fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
    }
    let meta = fs::symlink_metadata(&folder)?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0 && meta.uid() == fs::metadata(root)?.uid(),
        crate::language::Msg("server.apps.permissions")
    );
    Ok(folder)
}

async fn save(root: &Path, data: &Value) -> Result<Value> {
    ensure!(
        field(data, "replace").is_empty(),
        crate::language::Msg("server.apps.rotation")
    );
    let item = candidate(root, data).await?;
    let folder = secure_folder(root, item.id.starts_with("once-"))?;
    let dst = path(root, &item.id)?;
    let bytes = serde_json::to_vec(&item)?;
    ensure!(
        bytes.len() <= 128 * 1024,
        crate::language::Msg("server.apps.connection_size")
    );
    {
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new_in(&folder)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&dst)
            .map_err(|e| crate::language::Msg("server.apps.id_taken").because(e))?;
    }
    Ok(item.description())
}

pub async fn manage(root: &Path, action: &str, data: &Value) -> Result<Value> {
    match action {
        "save" => save(root, data).await,
        "usage"
        | "prepare-replacement"
        | "verify-replacement"
        | "switch-replacement"
        | "cancel-replacement" => rotation::run(root, action, data).await,
        "list" => Ok(Value::Array(
            files(root, false)?
                .into_iter()
                .map(|c| c.description())
                .collect(),
        )),
        "revoke" => {
            let _guard = crate::runtime::lock_raw(root)?;
            revoke(root, text(data, "id")?)?;
            Ok(json!({"ok":true}))
        }
        "expire" => {
            purge(root, None)?;
            Ok(json!(true))
        }
        "confirm-host" => {
            let _guard = crate::runtime::lock(root)?;
            let id = text(data, "id")?;
            let mut item = read(root, id)?;
            ensure!(
                item.kind == "git"
                    && item.known_host.is_empty()
                    && item.target.starts_with("ssh:")
                    && item.public_key == text(data, "public_key")?
                    && (item.expires == 0 || item.expires > now()),
                crate::language::Msg("server.apps.connection_changed")
            );
            item.known_host = git::host_key(
                &url::Url::parse(&item.target)?,
                text(data, "known_host")?.trim(),
            )?;
            write_atomic(&path(root, id)?, serde_json::to_vec(&item)?, 0o600)?;
            Ok(item.description())
        }
        "repositories" => {
            git::repositories(
                &read(root, text(data, "id")?)?,
                field(data, "query"),
                data.get("page")
                    .map_or(Some(1), Value::as_u64)
                    .ok_or(crate::language::Msg("server.apps.page"))?,
                data["private"] == true,
            )
            .await
        }
        "refs" => crate::runtime::refs(root, data).await,
        "image" => registry::inspect(root, data).await,
        "tags" => registry::releases(root, data).await,
        _ => bail!(crate::language::Msg("server.apps.connection_action")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::registry::{Auth, bases, host};

    #[tokio::test]
    async fn temporary_git_access_is_scoped_redacted_and_consumed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let repo = "https://git.example.test/team/app.git";
        let saved=manage(root,"save",&json!({"scope":"once","target":repo,"kind":"git","project":"app","login":"robot","secret":"private-test-only"})).await?;
        let id = text(&saved, "id")?;
        assert!(id.starts_with("once-"));
        assert!(!saved.to_string().contains("private-test-only"));
        assert_eq!(manage(root, "list", &json!({})).await?, json!([]));
        assert!(git_for(root, id, "other", repo).is_err());
        assert!(git_for(root, id, "app", "https://git.example.test/team/another.git").is_err());
        assert!(git_for(root, id, "app", "https://mirror.example.test/team/app.git").is_err());
        assert!(resolve(root, id, "app", "registry", "git.example.test").is_err());
        let access = git_for(root, id, "app", repo)?.unwrap();
        let mut cmd = program("/usr/bin/systemd-run");
        git::provision(&mut cmd, root, &access)?;
        assert!(!format!("{cmd:?}").contains("private-test-only"));
        assert_eq!(fs::metadata(root.join("access"))?.mode() & 0o777, 0o600);
        let mut cfg: Config = serde_json::from_value(
            json!({"project":"app","instance":"dev","repo":repo,"branch":"main","method":"docker","connections":{"git":id}}),
        )?;
        cfg.validate()?;
        let lease = Once::take(root, &cfg)?;
        cfg.connections.forget_once();
        assert!(cfg.connections.is_empty());
        drop(lease);
        assert!(read(root, id).is_err());
        assert!(path(root, "../active.json").is_err());
        Ok(())
    }

    #[tokio::test]
    async fn saved_grants_are_bound_to_base_rotatable_and_revocable() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut request = json!({"kind":"git","scope":"server","project":"app","target":"https://git.local/team/a.git","base":"https://git.local/team/","secret":"first"});
        let id = save(root, &request).await?["id"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(git_for(root, &id, "other", "https://git.local/team/b.git").is_ok());
        assert!(git_for(root, &id, "other", "https://git.local/team-2/a.git").is_err());
        request["secret"] = json!("second");
        request["replace"] = json!(id);
        assert!(save(root, &request).await.is_err());
        assert_eq!(read(root, &id)?.secret, "first");
        assert_eq!(candidate(root, &request).await?.secret, "second");
        request["target"] = json!("https://outside.test/team/a.git");
        assert!(candidate(root, &request).await.is_err());
        let list = manage(root, "list", &json!({})).await?;
        assert!(!list.to_string().contains("second"));
        assert!(
            manage(root, "repositories", &json!({"id":id}))
                .await
                .is_err()
        );
        purge(root, Some("app"))?;
        assert!(read(root, &id).is_ok());
        manage(root, "revoke", &json!({"id":id})).await?;
        assert!(read(root, &id).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn generated_deploy_key_only_exposes_public_half_and_requires_pinned_host() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut request = json!({"kind":"git","scope":"project","project":"shop","target":"ssh://git@git.local:2222/team/a.git","generate":true});
        assert!(save(root, &request).await.is_err());
        request["known_host"] = json!(
            "[git.local]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFWc8Q9D5+88VDpKQpCH+1IB1v+ufU5qFvY1q93bXZ9q"
        );
        let desc = save(root, &request).await?;
        assert!(text(&desc, "public_key")?.starts_with("ssh-ed25519 "));
        assert!(!desc.to_string().contains("PRIVATE KEY"));
        let c = read(root, text(&desc, "id")?)?;
        let mut cmd = program("/usr/bin/systemd-run");
        git::provision(&mut cmd, root, &c)?;
        assert!(format!("{cmd:?}").contains("StrictHostKeyChecking=yes"));
        assert!(!format!("{cmd:?}").contains("PRIVATE KEY"));
        purge(root, Some("shop"))?;
        assert!(read(root, text(&desc, "id")?).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn single_repo_key_pins_github_and_is_never_an_account_credential() -> Result<()> {
        use base64::{
            Engine,
            engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
        };
        use sha2::{Digest, Sha256};
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let repo = "ssh://git@github.com/team/shop.git";
        let args = json!({"kind":"git","scope":"server","provider":"github","target":repo,"generate":true,"defer_host":true});
        let item = save(root, &args).await?;
        assert!(
            item["public_key"]
                .as_str()
                .unwrap()
                .starts_with("ssh-ed25519 ")
        );
        assert_eq!(item["needs_host_key"], false);
        let id = text(&item, "id")?;
        let key = git_for(root, id, "shop", repo)?.unwrap();
        let bytes = STANDARD.decode(key.known_host.split_ascii_whitespace().nth(2).unwrap())?;
        assert_eq!(
            STANDARD_NO_PAD.encode(Sha256::digest(bytes)),
            "+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
        );
        assert!(git_for(root, id, "app", "ssh://git@github.com/team/other.git").is_err());
        assert!(git_for(root, id, "app", "https://github.com/team/shop.git").is_err());
        assert!(git_for(root, id, "app", "ssh://git@github.com/team/shop.git.git").is_err());
        assert!(git_for(root, id, "app", "ssh://git@github.com/team/shop").is_ok());
        let serialized = manage(root, "list", &json!({})).await?.to_string();
        assert!(!serialized.contains("PRIVATE KEY") && !serialized.contains(&key.secret));
        assert!(
            manage(root, "repositories", &json!({"id":id}))
                .await
                .is_err()
        );
        let mut wrong = args.clone();
        wrong["known_host"] = json!("github.com ssh-ed25519 forged");
        assert!(save(root, &wrong).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn personal_git_can_generate_before_pin_but_never_connect_or_swap_its_host() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let repo = "ssh://git@git.example.test:2222/private/shop.git";
        let item=save(root,&json!({"kind":"git","scope":"project","project":"shop","target":repo,"generate":true,"defer_host":true})).await?;
        let id = text(&item, "id")?;
        assert_eq!(item["needs_host_key"], true);
        assert!(git_for(root, id, "shop", repo).is_err());
        let mut verify =
            json!({"id":id,"public_key":item["public_key"],"known_host":"ssh-ed25519 invalid"});
        assert!(manage(root, "confirm-host", &verify).await.is_err());
        verify["known_host"] = json!(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFWc8Q9D5+88VDpKQpCH+1IB1v+ufU5qFvY1q93bXZ9q"
        );
        let done = manage(root, "confirm-host", &verify).await?;
        assert_eq!(done["needs_host_key"], false);
        assert_eq!(done["public_key"], item["public_key"]);
        assert!(
            git_for(root, id, "shop", repo)?
                .unwrap()
                .known_host
                .starts_with("[git.example.test]:2222 ssh-ed25519 ")
        );
        assert!(manage(root, "confirm-host", &verify).await.is_err());
        assert!(
            git_for(
                root,
                id,
                "shop",
                "ssh://git@git.example.test:2221/private/shop.git"
            )
            .is_err()
        );
        assert!(git_for(root, id, "other", repo).is_err());
        assert!(
            manage(root, "repositories", &json!({"id":id,"page":0}))
                .await
                .is_err()
        );
        Ok(())
    }

    #[tokio::test]
    async fn registry_profiles_are_separate_and_temporary_files_disappear() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let mut links = BTreeMap::new();
        for server in ["registry.example.test:5000", "docker.io"] {
            let desc=save(root,&json!({"kind":"registry","scope":"project","project":"app","target":server,"login":"test","secret":"test-only-password"})).await?;
            let id = text(&desc, "id")?;
            assert!(resolve(root, id, "app", "git", server).is_err());
            assert!(resolve(root, id, "app", "registry", "other.test").is_err());
            links.insert(server, id.to_owned());
        }
        let cfg: Config = serde_json::from_value(
            json!({"project":"app","instance":"prod","method":"compose","source":"app.yaml","connections":{"registries":links}}),
        )?;
        let auth = Auth::from_config(root, &cfg)?;
        let mut cmd = program("/usr/bin/docker");
        auth.apply(&mut cmd);
        let env = cmd
            .as_std()
            .get_envs()
            .find(|(k, _)| *k == "DOCKER_CONFIG")
            .and_then(|(_, v)| v)
            .unwrap();
        let p = Path::new(env).join("config.json");
        let json: Value = serde_json::from_slice(&fs::read(&p)?)?;
        assert!(json["auths"]["https://index.docker.io/v1/"]["auth"].is_string());
        assert!(json["auths"]["registry.example.test:5000"]["auth"].is_string());
        assert!(auth.enabled());
        drop(auth);
        assert!(!p.exists());
        Ok(())
    }

    #[tokio::test]
    async fn stale_grants_and_private_error_details_are_not_exposed() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path();
        let data = json!({"kind":"registry","scope":"once","project":"shop","target":"ghcr.io","login":"demo","secret":"private-test"});
        let desc = save(root, &data).await?;
        let id = text(&desc, "id")?;
        let mut item = read(root, id)?;
        item.expires = 1;
        write_atomic(&path(root, id)?, serde_json::to_vec(&item)?, 0o600)?;
        assert!(resolve(root, id, "shop", "registry", "ghcr.io").is_err());
        manage(root, "expire", &json!({})).await?;
        assert!(read(root, id).is_err());
        let err = checked_output(
            program("/bin/sh").args(["-c", "echo 'certificate error private-test' >&2; exit 1"]),
            2,
            true,
        )
        .await
        .unwrap_err();
        for (tag, word) in [
            ("en", "certificate"),
            ("ru", "сертификат"),
            ("de", "Zertifikat"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let body = crate::problem::executor_reply(&err);
                    assert_eq!(body["presentation"]["key"], "server.apps.git_certificate");
                    assert!(body["error"].as_str().unwrap().contains(word));
                    assert!(!body.to_string().contains("private-test"));
                })
                .await;
        }
        assert_eq!(host("nginx:alpine"), "docker.io");
        assert_eq!(host("team/app:tag"), "docker.io");
        assert_eq!(host("reg.example:5000/example/a:v1"), "reg.example:5000");
        assert_eq!(bases(b"from --platform=linux/arm64 ghcr.io/team/project:tag AS build\nFROM build\nFROM scratch\nFROM $DYNAMIC"),["ghcr.io/team/project:tag"]);
        Ok(())
    }
}
