//! Root-side release bookkeeping. Workload users cannot edit the manifests,
//! generated units, environment files, or another instance's working directory.
use crate::{
    broker::{output, program},
    deploy::{Change, Config, Deployment, Method, Runtime, branch, check_repo},
    now,
    util::{digest, safe_file, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

#[path = "deploy_review.rs"]
pub(crate) mod deploy_review;
#[path = "launch_state.rs"]
pub(crate) mod launch_state;
#[path = "native_activation.rs"]
pub(crate) mod native_activation;

pub const SOURCES: &str = "/srv/arivo/sources";
pub const APPS: &str = "/var/lib/arivo-apps";
pub fn workload_id(id: &str) -> String {
    format!("arivo-{}", &digest(id)[..16])
}
pub fn state_dir(root: &Path, id: &str) -> PathBuf {
    root.join("instances").join(workload_id(id))
}
pub fn release_dir(item: &Deployment) -> PathBuf {
    #[cfg(test)]
    if let Ok(path) =
        lifecycle_tests::SANDBOX.try_with(|dir| dir.join("work").join(&item.runtime.release))
    {
        return path;
    }
    Path::new(APPS)
        .join(item.config.runtime())
        .join(&item.runtime.release)
}
pub fn control_dir(root: &Path, item: &Deployment) -> PathBuf {
    state_dir(root, &item.config.id()).join(&item.runtime.release)
}
pub(crate) fn lock(root: &Path) -> Result<fs::File> {
    let fp = lock_raw(root)?;
    crate::netchange::guard(root)?;
    crate::ssh_config::guard(root)?;
    Ok(fp)
}
pub(crate) fn lock_raw(root: &Path) -> Result<fs::File> {
    let fp = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("deployment.lock"))?;
    match fp.try_lock() {
        Ok(()) => (),
        Err(fs::TryLockError::WouldBlock) => bail!(crate::problem::Busy::Project),
        Err(error) => return Err(crate::language::Msg("server.busy.lock_failed").because(error)),
    }
    Ok(fp)
}
fn mkdir(path: &Path, mode: u32) -> Result<()> {
    if !path.exists() {
        fs::create_dir(path)?;
    }
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.uid() == 0,
        crate::language::Msg("server.deploy.directory")
    );
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}
pub fn inside(root: &Path, relative: &str) -> Result<PathBuf> {
    if relative == "." || relative.is_empty() {
        return Ok(root.to_owned());
    }
    safe_file(relative)?;
    let mut path = root.to_path_buf();
    for p in relative.split('/') {
        path.push(p);
        let meta = fs::symlink_metadata(&path)
            .map_err(|e| crate::language::Msg("server.deploy.not_found").because(e))?;
        ensure!(
            meta.is_file() || meta.is_dir(),
            crate::language::Msg("server.deploy.regular")
        );
    }
    Ok(path)
}
pub fn read_limited(file: &Path, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    ensure!(
        fs::symlink_metadata(file)?.is_file(),
        crate::language::Msg("server.deploy.regular_file")
    );
    let mut out = Vec::new();
    fs::File::open(file)?
        .take(limit + 1)
        .read_to_end(&mut out)?;
    ensure!(
        out.len() as u64 <= limit,
        crate::language::Msg("server.deploy.file_size")
    );
    Ok(out)
}
pub fn active(root: &Path, id: &str) -> Result<Deployment> {
    let mut item: Deployment = serde_json::from_slice(
        &fs::read(state_dir(root, id).join("active.json"))
            .map_err(|e| crate::language::Msg("server.deploy.release").because(e))?,
    )?;
    ensure!(
        item.config.id() == id,
        crate::language::Msg("server.deploy.target")
    );
    if !item.config.template.is_empty()
        && item.config.recipe.is_none()
        && !item.config.template_hash.is_empty()
        && crate::templates::source(&item.config.template)
            .is_ok_and(|bytes| digest(bytes) != item.config.template_hash)
        && let Ok(source) = frozen_compose(root, &item)
    {
        crate::recipes::use_installed(&mut item.config, &source)?;
    }
    Ok(item)
}
// Only an explicit removal receipt can invalidate a SQLite entry. An absent
// directory (for example during recovery of a mount) is not proof of removal.
pub(crate) fn deployment_index(
    root: &Path,
) -> Result<std::collections::BTreeMap<String, Option<String>>> {
    let _lock = lock_raw(root)?;
    visit_active(root, |_| Ok(()))
}

// The caller holds deployment.lock. Only committed manifests may supply
// the set of consumers for a credential change.
pub(crate) fn visit_active(
    root: &Path,
    mut visit: impl FnMut(&Deployment) -> Result<()>,
) -> Result<std::collections::BTreeMap<String, Option<String>>> {
    let base = root.join("instances");
    let mut result = std::collections::BTreeMap::new();
    if !base.try_exists()? {
        return Ok(result);
    }
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let active = entry.path().join("active.json");
        let removed = entry.path().join("removed");
        let (id, fingerprint) = if active.try_exists()? {
            let item: Deployment = serde_json::from_slice(&read_limited(&active, 1024 * 1024)?)?;
            visit(&item)?;
            (item.config.id(), Some(item.fingerprint()?))
        } else if removed.try_exists()? {
            (String::from_utf8(read_limited(&removed, 128)?)?, None)
        } else {
            continue;
        };
        ensure!(
            entry.file_name() == workload_id(&id).as_str(),
            crate::language::Msg("server.deploy.instance_record")
        );
        result.insert(id, fingerprint);
    }
    Ok(result)
}
/// Manifests reserve the port while an instance is stopped, even if a controller
/// has not yet synced its copy of the deployment. Never return credentials.
pub(crate) struct Reservation {
    pub owner: String,
    pub ports: Vec<crate::deploy::ContainerPort>,
    pub dns: Option<crate::network_templates::Access>,
    pub host: u16,
    pub published: u16,
    pub running: bool,
    pub direct_public: bool,
    pub method: Method,
}
pub(crate) fn reservations(root: &Path) -> Result<Vec<Reservation>> {
    // Do not materialize environment variables, build scripts or route lists
    // while determining the owner. Parse only the fields needed for sockets.
    #[derive(serde::Deserialize)]
    struct App {
        project: String,
        instance: String,
        method: Method,
        #[serde(default)]
        port: u16,
        #[serde(default)]
        bind: u16,
        #[serde(default)]
        ports: Vec<crate::deploy::ContainerPort>,
        #[serde(default)]
        dns: Option<crate::network_templates::Access>,
        #[serde(default)]
        publish: u16,
        #[serde(default)]
        direct: bool,
        #[serde(default)]
        direct_public: bool,
    }
    #[derive(serde::Deserialize)]
    struct Status {
        running: bool,
    }
    #[derive(serde::Deserialize)]
    struct Manifest {
        config: App,
        runtime: Status,
    }
    let path = root.join("instances");
    let mut list = Vec::new();
    if path.exists() {
        for dir in fs::read_dir(path)? {
            let dir = dir?;
            if !dir.file_type()?.is_dir() {
                continue;
            }
            let path = dir.path().join("active.json");
            if path.try_exists()? {
                let d: Manifest = serde_json::from_slice(&read_limited(&path, 1024 * 1024)?)?;
                let cfg = d.config;
                let owner = format!("{}:{}", cfg.project, cfg.instance);
                ensure!(
                    dir.file_name() == workload_id(&owner).as_str(),
                    crate::language::Msg("server.deploy.instance_record")
                );
                list.push(Reservation {
                    owner,
                    ports: cfg.ports,
                    dns: cfg.dns,
                    method: cfg.method,
                    host: cfg.method.host_port(cfg.port, cfg.bind, cfg.direct),
                    published: cfg.publish,
                    running: d.runtime.running,
                    direct_public: cfg.direct_public,
                });
            }
        }
    }
    Ok(list)
}

pub fn configure_access(root: &Path, cfg: &mut Config) -> Result<()> {
    if !cfg.template.is_empty()
        && cfg.recipe.is_none()
        && !cfg.template_hash.is_empty()
        && cfg.installed_source.is_none()
        && digest(crate::templates::source(&cfg.template)?) != cfg.template_hash
    {
        // The panel cannot supply recipe bytes. Recover them independently
        // for an edit when a newer built-in has different required settings.
        let current = active(root, &cfg.id())?;
        ensure!(
            current.config.template_hash == cfg.template_hash,
            crate::language::Msg("server.deploy.installed_revision")
        );
        preserve_template(&current, cfg)?;
    }
    cfg.direct = crate::gateway::engine(root)? == crate::gateway::Engine::None;
    if cfg.direct {
        ensure!(
            cfg.domains.is_empty() && cfg.paths.is_empty(),
            crate::language::Msg("server.deploy.proxy")
        );
        ensure!(
            cfg.publish == 0 || cfg.direct_public,
            crate::language::Msg("server.deploy.confirm_direct")
        );
    } else {
        ensure!(
            !cfg.direct_public,
            crate::language::Msg("server.deploy.proxy_changed")
        );
    }
    cfg.validate()
}
pub(crate) fn save(root: &Path, item: &Deployment) -> Result<()> {
    let data = serde_json::to_vec(item)?;
    write_atomic(&control_dir(root, item).join("manifest.json"), &data, 0o600)?;
    let dir = state_dir(root, &item.config.id());
    write_atomic(&dir.join("active.json"), data, 0o600)?;
    // The active manifest takes precedence. Do not lose the old tombstone
    // if publishing a replacement deployment fails.
    if dir.join("removed").is_file() {
        let _ = fs::remove_file(dir.join("removed"));
    }
    Ok(())
}

async fn user(name: &str) -> Result<(u32, bool)> {
    let created = !fs::read_to_string("/etc/passwd")?
        .lines()
        .any(|l| l.starts_with(&format!("{name}:")));
    if created {
        output(
            program("/usr/sbin/useradd").args([
                "--system",
                "--user-group",
                "--no-create-home",
                "--home-dir",
                "/nonexistent",
                "--shell",
                "/usr/sbin/nologin",
                name,
            ]),
            15,
            8192,
        )
        .await?;
        if name == "arivo-reader" {
            write_atomic(Path::new("/etc/arivo/reader-created"), b"1", 0o600)?;
        }
    }
    let users = fs::read_to_string("/etc/passwd")?;
    let fields = users
        .lines()
        .find(|l| l.starts_with(&format!("{name}:")))
        .ok_or(crate::language::Msg("server.deploy.system_user"))?
        .split(':')
        .collect::<Vec<_>>();
    ensure!(
        fields.get(5) == Some(&"/nonexistent") && fields.get(6) == Some(&"/usr/sbin/nologin"),
        crate::language::Msg("server.deploy.account_taken")
    );
    let uid: u32 = fields[2].parse()?;
    ensure!(uid > 0, crate::language::Msg("server.deploy.account"));
    Ok((uid, created))
}
pub async fn job(
    user: &str,
    work: &Path,
    bin: &str,
    args: &[&str],
    seconds: u64,
) -> Result<Vec<u8>> {
    run_job(user, work, bin, args, seconds, None).await
}
async fn run_job(
    user: &str,
    work: &Path,
    bin: &str,
    args: &[&str],
    seconds: u64,
    access: Option<&crate::connections::Credential>,
) -> Result<Vec<u8>> {
    let mut cmd = program("/usr/bin/systemd-run");
    let _credentials = if let Some(c) = access {
        // The systemd manager cannot read a broker service's PrivateTmp.
        let dir = tempfile::Builder::new()
            .prefix("arivo-git-")
            .tempdir_in("/run")?;
        crate::connections::git::provision(&mut cmd, dir.path(), c)?;
        Some(dir)
    } else {
        None
    };
    cmd.args([
        "--collect",
        "--quiet",
        "--pipe",
        "--wait",
        "--service-type=exec",
    ])
    .arg(format!("--uid={user}"))
    .arg(format!("--working-directory={}", work.display()))
    .args([
        "-p",
        "NoNewPrivileges=yes",
        "-p",
        "PrivateTmp=yes",
        "-p",
        "PrivateDevices=yes",
        "-p",
        "ProtectSystem=strict",
        "-p",
        "ProtectHome=yes",
        "-p",
        "RestrictSUIDSGID=yes",
        "-p",
        "ProtectKernelTunables=yes",
        "-p",
        "ProtectControlGroups=yes",
        "-p",
        "ProtectKernelModules=yes",
        "-p",
        "MemoryMax=45%",
        "-p",
        "TasksMax=96",
        "-p",
        "CPUQuota=80%",
        "-p",
        "LimitFSIZE=512M",
        "--setenv=GIT_TERMINAL_PROMPT=0",
        "--setenv=GIT_CONFIG_NOSYSTEM=1",
    ])
    .arg(format!("--setenv=HOME={}", work.display()))
    .arg(format!("--property=ReadWritePaths={}", work.display()))
    .arg(format!("--property=RuntimeMaxSec={seconds}"))
    .arg("--");
    if access.is_some_and(|c| c.has_ca()) {
        // Transient systemd-run units do not expand %d in --setenv. Resolve
        // the private credential directory in the unit, with all user input
        // passed as distinct arguments and no shell interpolation.
        cmd.args([
            "/bin/sh",
            "-ec",
            r#"export GIT_SSL_CAINFO="$CREDENTIALS_DIRECTORY/ca"; exec /usr/bin/git "$@""#,
            "arivo",
        ]);
    } else {
        cmd.arg(bin);
    }
    cmd.args(args);
    if bin == "/usr/bin/git" {
        crate::connections::checked_output(&mut cmd, seconds + 5, true).await
    } else {
        output(&mut cmd, seconds + 5, 4 * 1024 * 1024).await
    }
}
async fn clone_git(
    repo: &str,
    git_branch: &str,
    work: &Path,
    account: &str,
    access: Option<&crate::connections::Credential>,
) -> Result<String> {
    check_repo(repo)?;
    ensure!(
        branch(git_branch),
        crate::language::Msg("server.deploy.branch_name")
    );
    // A pin can be a full object ID. Avoid an implicit fallback to the default
    // branch or an unreviewed full clone when a server disallows SHA fetches.
    if commit_id(git_branch) {
        git_job(account, work, &["init", "--quiet", "repo"], 12, None).await?;
        git_job(
            account,
            work,
            &[
                "-C",
                "repo",
                "fetch",
                "--no-tags",
                "--depth=1",
                "--",
                repo,
                git_branch,
            ],
            150,
            access,
        )
        .await?;
        git_job(
            account,
            work,
            &["-C", "repo", "checkout", "--detach", "FETCH_HEAD"],
            25,
            None,
        )
        .await?;
    } else {
        git_job(
            account,
            work,
            &[
                "clone",
                "--no-tags",
                "--depth=1",
                "--single-branch",
                "--branch",
                git_branch,
                "--",
                repo,
                "repo",
            ],
            150,
            access,
        )
        .await?;
    }
    let head = git_job(account, work, &["-C", "repo", "rev-parse", "HEAD"], 8, None).await?;
    let revision = String::from_utf8(head)?.trim().to_owned();
    ensure!(
        commit_id(&revision)
            && (!commit_id(git_branch) || revision.eq_ignore_ascii_case(git_branch)),
        crate::language::Msg("server.deploy.git_confirm")
    );
    Ok(revision)
}

pub(crate) fn commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|v| v.is_ascii_hexdigit())
}

pub(crate) async fn git_job(
    account: &str,
    work: &Path,
    args: &[&str],
    seconds: u64,
    access: Option<&crate::connections::Credential>,
) -> Result<Vec<u8>> {
    let mut fixed = vec![
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "http.followRedirects=false",
        "-c",
        "protocol.file.allow=never",
    ];
    fixed.extend_from_slice(args);
    run_job(account, work, "/usr/bin/git", &fixed, seconds, access).await
}

pub(crate) async fn reader_workspace(prefix: &str) -> Result<tempfile::TempDir> {
    mkdir(Path::new(APPS), 0o711)?;
    let dir = tempfile::Builder::new().prefix(prefix).tempdir_in(APPS)?;
    let (uid, _) = user("arivo-reader").await?;
    std::os::unix::fs::chown(dir.path(), Some(uid), None)?;
    Ok(dir)
}

async fn references(
    repo: &str,
    access: Option<&crate::connections::Credential>,
    patterns: &[&str],
) -> Result<Vec<(String, String)>> {
    check_repo(repo)?;
    let dir = reader_workspace("version-").await?;
    let account = "arivo-reader";
    let mut args = vec!["ls-remote", "--", repo];
    args.extend_from_slice(patterns);
    let bytes = git_job(account, dir.path(), &args, 30, access).await?;
    let raw = String::from_utf8(bytes)?;
    Ok(raw
        .lines()
        .filter_map(|line| {
            let (sha, name) = line.split_once('\t')?;
            commit_id(sha).then(|| (name.to_owned(), sha.to_owned()))
        })
        .collect())
}

pub(crate) async fn check_reference(
    repo: &str,
    reference: &str,
    access: Option<&crate::connections::Credential>,
) -> Result<String> {
    // git_head accepts an already pinned SHA for local comparisons. A proof
    // of access needs the actual server to supply that commit.
    if commit_id(reference) {
        let dir = reader_workspace("verify-ref-").await?;
        return clone_git(repo, reference, dir.path(), "arivo-reader", access).await;
    }
    if reference.is_empty() {
        return references(repo, access, &["HEAD"])
            .await?
            .into_iter()
            .next()
            .map(|(_, sha)| sha)
            .ok_or_else(|| crate::language::Msg("server.deploy.no_revision").into());
    }
    git_head(repo, reference, access).await
}

pub async fn refs(root: &Path, data: &Value) -> Result<Value> {
    use crate::util::{field, text};
    let repo = text(data, "repo")?;
    let credentials = crate::connections::git_for(
        root,
        field(data, "git_access"),
        field(data, "project"),
        repo,
    )?;
    if let Some(reference) = data.get("verify_ref") {
        let name = reference
            .as_str()
            .ok_or(crate::language::Msg("server.deploy.ref"))?;
        ensure!(!name.is_empty(), crate::language::Msg("server.deploy.ref"));
        let commit = check_reference(repo, name, credentials.as_ref()).await?;
        return Ok(json!({"commit":commit,"reference":name}));
    }
    let rows = references(repo, credentials.as_ref(), &["refs/heads/*", "refs/tags/*"]).await?;
    let mut items = vec![];
    for (name, sha) in &rows {
        for (prefix, kind) in [("refs/heads/", "branch"), ("refs/tags/", "tag")] {
            if let Some(value) = name.strip_prefix(prefix)
                && branch(value)
                && items.len() < 250
            {
                items.push(json!({"value":value,"kind":kind,"sha":sha}));
            }
        }
    }
    Ok(json!({"items":items}))
}

fn check_push_head(
    rows: &[(String, String)],
    cfg: &Config,
    old: &Deployment,
    checked: Option<&str>,
    create: Option<&str>,
) -> Result<()> {
    let head = format!("refs/heads/{}", cfg.branch);
    let revision = &rows
        .iter()
        .find(|(name, _)| name == &head)
        .ok_or(crate::language::Msg("server.deploy.branch_gone"))?
        .1;
    ensure!(
        if let Some(expected) = create {
            expected == revision
        } else {
            checked == Some(crate::versions::git_check(old, revision).as_str())
        },
        crate::language::Msg("server.deploy.push_stale")
    );
    Ok(())
}

pub async fn git_head(
    repo: &str,
    git_branch: &str,
    access: Option<&crate::connections::Credential>,
) -> Result<String> {
    check_repo(repo)?;
    ensure!(
        branch(git_branch),
        crate::language::Msg("server.deploy.branch_name")
    );
    if commit_id(git_branch) {
        return Ok(git_branch.to_ascii_lowercase());
    }
    let head = format!("refs/heads/{git_branch}");
    let tag = format!("refs/tags/{git_branch}");
    let peeled = format!("{tag}^{{}}");
    let rows = references(repo, access, &[&head, &tag, &peeled]).await?;
    for wanted in [head, peeled, tag] {
        if let Some((_, sha)) = rows.iter().find(|(name, _)| name == &wanted) {
            return Ok(sha.clone());
        }
    }
    anyhow::bail!(crate::language::Msg("server.deploy.git_ref"))
}

/// Read a candidate with the same restricted Git job used for detection.
/// The temporary checkout is never used for a build or served to a client.
pub(crate) async fn review_checkout(
    root: &Path,
    cfg: &Config,
) -> Result<(tempfile::TempDir, String)> {
    let access = crate::connections::git_for(root, &cfg.connections.git, &cfg.project, &cfg.repo)?;
    mkdir(Path::new(APPS), 0o711)?;
    let dir = tempfile::Builder::new()
        .prefix("review-")
        .tempdir_in(APPS)?;
    let (uid, _) = user("arivo-reader").await?;
    std::os::unix::fs::chown(dir.path(), Some(uid), None)?;
    let revision = clone_git(
        &cfg.repo,
        &cfg.branch,
        dir.path(),
        "arivo-reader",
        access.as_ref(),
    )
    .await?;
    Ok((dir, revision))
}

pub async fn detect(
    root: &Path,
    repo: &str,
    git_branch: &str,
    directory: &str,
    project: &str,
    id: &str,
) -> Result<Value> {
    let access = crate::connections::git_for(root, id, project, repo)?;
    let d = reader_workspace("detect-").await?;
    let name = "arivo-reader";
    let revision = clone_git(repo, git_branch, d.path(), name, access.as_ref()).await?;
    let path = inside(&d.path().join("repo"), directory)?;
    let mut result = discover_files(&path, &revision)?;
    if let Ok(file) = inside(&path, "Dockerfile")
        && file.is_file()
    {
        result["base_images"] = json!(crate::connections::registry::bases(&read_limited(
            &file,
            256 * 1024
        )?));
    }
    Ok(result)
}

fn compose_filename(path: &str) -> bool {
    let Some(stem) = path
        .strip_suffix(".yaml")
        .or_else(|| path.strip_suffix(".yml"))
    else {
        return false;
    };
    ["compose", "docker-compose"].iter().any(|base| {
        stem == *base
            || stem
                .strip_prefix(base)
                .is_some_and(|suffix| suffix.starts_with(['.', '-']))
    })
}
fn discover_files(path: &Path, revision: &str) -> Result<Value> {
    let mut candidates = std::collections::BTreeSet::new();
    let mut files = vec![];
    let mut compose = serde_json::Map::new();
    for entry in fs::read_dir(path)?.take(1024).flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !entry.file_type()?.is_file() || safe_file(&name).is_err() {
            continue;
        }
        if compose_filename(&name) {
            candidates.insert(name);
        } else if name.ends_with(".csproj")
            || matches!(
                name.as_str(),
                "Dockerfile"
                    | "Cargo.toml"
                    | "package.json"
                    | "go.mod"
                    | "pyproject.toml"
                    | "requirements.txt"
                    | "Makefile"
            )
        {
            files.push(name);
        }
    }
    files.sort();
    let mut ranked = vec![];
    for file in candidates.into_iter().take(16) {
        let result = read_limited(&path.join(&file), 256 * 1024)
            .and_then(|bytes| crate::compose::inspect(&bytes));
        let (rank, hints) = match result {
            Ok(mut info) => {
                info.enrich(path);
                (info.rank(), info.view())
            }
            Err(_) => {
                let issue = crate::language::Msg("server.compose.syntax");
                (
                    0,
                    json!({"issue":issue.english(),"labels":{"issue":issue.presentation()}}),
                )
            }
        };
        compose.insert(file.clone(), hints);
        let variant = !matches!(
            file.as_str(),
            "compose.yaml" | "compose.yml" | "docker-compose.yml" | "docker-compose.yaml"
        );
        ranked.push((std::cmp::Reverse(rank), variant, file));
    }
    ranked.sort();
    let recommended = ranked
        .first()
        .filter(|(rank, _, _)| rank.0 > 0)
        .map(|(_, _, s)| s.clone());
    let mut ordered = ranked.into_iter().map(|(_, _, s)| s).collect::<Vec<_>>();
    ordered.extend(files);
    let profiles = crate::code_profiles::detect(path, &ordered);
    Ok(
        json!({"files":ordered,"commit":revision,"compose":compose,"recommended":recommended,"profiles":profiles}),
    )
}

pub fn working_dir(item: &Deployment) -> Result<PathBuf> {
    let work = release_dir(item);
    if item.config.repo.is_empty() {
        return Ok(work);
    }
    inside(&work.join("repo"), &item.config.directory)
}
pub fn compose_path(item: &Deployment) -> Result<PathBuf> {
    let base = if item.config.repo.is_empty() {
        PathBuf::from(SOURCES)
    } else {
        working_dir(item)?
    };
    inside(&base, &item.config.source)
}
pub fn compose_source(item: &Deployment) -> Result<Vec<u8>> {
    if !item.config.compose_yaml.is_empty() {
        return Ok(item.config.compose_yaml.as_bytes().to_vec());
    }
    if item.config.template.is_empty() && item.config.repo.is_empty() {
        return crate::sources::read_compose(&item.config.source);
    }
    if item.config.template.is_empty() {
        read_limited(&compose_path(item)?, 256 * 1024)
    } else {
        Ok(crate::recipes::bytes(&item.config)?.into_owned())
    }
}
/// The release's private snapshot, never a fallback to a mutable workspace.
pub(crate) fn frozen_compose(root: &Path, item: &Deployment) -> Result<Vec<u8>> {
    if !item.config.template.is_empty() {
        let saved = control_dir(root, item).join("template.yaml");
        let bytes = if saved.try_exists()? {
            read_limited(&saved, 256 * 1024)?
        } else {
            compose_source(item)?
        };
        ensure!(
            item.config.template_hash.is_empty() || item.config.template_hash == digest(&bytes),
            crate::language::Msg("server.deploy.installed_revision")
        );
        return Ok(bytes);
    }
    if !item.config.compose_yaml.is_empty() {
        return compose_source(item);
    }
    read_limited(
        &control_dir(root, item).join("compose-source.yaml"),
        256 * 1024,
    )
    .map_err(|e| crate::language::Msg("server.deploy.compose_copy").because(e))
}

pub async fn preview_on(root: &Path, cfg: &Config, placement: bool) -> Result<Value> {
    let mut resolved;
    let existing = !cfg.template.is_empty()
        && state_dir(root, &cfg.id())
            .join("active.json")
            .try_exists()?;
    let cfg = if existing {
        resolved = cfg.clone();
        let current = active(root, &cfg.id())?;
        crate::template_update::check_immich_storage(root, &current)?;
        preserve_template(&current, &mut resolved)?;
        &resolved
    } else {
        cfg
    };
    cfg.validate()?;
    if !cfg.domains.is_empty() {
        crate::routes::check_app_matches(cfg, crate::routes::list(root)?)?;
    }
    let access = if cfg.repo.is_empty() {
        None
    } else {
        crate::connections::git_for(root, &cfg.connections.git, &cfg.project, &cfg.repo)?
    };
    for (host, id) in &cfg.connections.registries {
        crate::connections::resolve(root, id, &cfg.project, "registry", host)?;
    }
    if !cfg.template.is_empty() {
        crate::templates::check_host(cfg)?;
        let retained = if existing {
            None
        } else {
            crate::uninstall::check_reuse(root, cfg, placement)?
        };
        let source = crate::recipes::bytes(cfg)?;
        let mut result = crate::compose::preview(&source, cfg)?;
        if !existing && cfg.image_tag.is_some() {
            let install = crate::template_update::install(root, cfg, &source).await?;
            if let Some(saved) = retained {
                saved.check_pins(&install.pins)?;
            }
            result["template_hash"] = json!(digest(&source));
            result["hash"] = json!(install.hash);
            result["template_pins"] = json!(install.pins);
        }
        if placement && cfg.template == "plainstats" {
            // This recipe uses a pinned tag, not a branch. Stage verifies its checkout.
            result["revision"] = json!(crate::templates::PLAINSTATS_COMMIT);
        }
        deploy_review::attach(&mut result, root, cfg, Some(&source), None)?;
        return Ok(result);
    }
    if cfg.method != Method::Compose {
        if cfg.method == Method::Systemd && cfg.repo.is_empty() {
            crate::sources::check_binary(&cfg.source)?;
            let account = if Path::new(APPS).join(cfg.runtime()).exists() {
                cfg.runtime()
            } else {
                "arivo-reader".into()
            };
            user(&account).await?;
            job(
                &account,
                Path::new(SOURCES),
                "/usr/bin/test",
                &["-r", &cfg.source],
                10,
            )
            .await
            .map_err(|e| crate::language::Msg("server.deploy.program_access").because(e))?;
        }
        let mut result = json!({"changes":[], "bind":cfg.host_port(), "service":cfg.source});
        if placement && cfg.method == Method::Systemd {
            result["systemd_verification"] = json!(true);
        }
        if !cfg.repo.is_empty() && cfg.method == Method::Docker {
            let (checkout, revision) = review_checkout(root, cfg).await?;
            let base = inside(&checkout.path().join("repo"), &cfg.directory)?;
            result["revision"] = json!(revision);
            deploy_review::attach(&mut result, root, cfg, None, Some(&base))?;
        } else {
            if !cfg.repo.is_empty() {
                result["revision"] =
                    json!(git_head(&cfg.repo, &cfg.branch, access.as_ref()).await?);
            }
            deploy_review::attach(&mut result, root, cfg, None, None)?;
        }
        return Ok(result);
    }
    if !cfg.compose_yaml.is_empty() {
        let bytes = cfg.compose_yaml.as_bytes();
        let mut result = crate::compose::preview(bytes, cfg)?;
        if result["choose_service"] != true {
            deploy_review::attach(&mut result, root, cfg, Some(bytes), None)?;
        }
        return Ok(result);
    }
    let d;
    let mut revision = None;
    let (base, bytes) = if cfg.repo.is_empty() {
        (
            PathBuf::from(SOURCES),
            crate::sources::read_compose(&cfg.source)?,
        )
    } else {
        mkdir(Path::new(APPS), 0o711)?;
        d = tempfile::Builder::new()
            .prefix("preview-")
            .tempdir_in(APPS)?;
        let (uid, _) = user("arivo-reader").await?;
        std::os::unix::fs::chown(d.path(), Some(uid), None)?;
        revision = Some(
            clone_git(
                &cfg.repo,
                &cfg.branch,
                d.path(),
                "arivo-reader",
                access.as_ref(),
            )
            .await?,
        );
        let base = inside(&d.path().join("repo"), &cfg.directory)?;
        let bytes = read_limited(&inside(&base, &cfg.source)?, 256 * 1024)?;
        (base, bytes)
    };
    let mut result = crate::compose::preview(&bytes, cfg)?;
    if let Some(commit) = revision {
        result["revision"] = json!(commit);
    }
    if result["choose_service"] != true {
        let plan = crate::compose::plan(&bytes, cfg, "preview")?;
        let folder = inside(&base, &cfg.source)?;
        let context = folder
            .parent()
            .ok_or(crate::language::Msg("server.deploy.folder"))?;
        crate::sources::check_builds(context, &plan)?;
        let mut bases = std::collections::BTreeMap::new();
        for (image, dir, file) in &plan.builds {
            let path = inside(&inside(context, dir)?, file)?;
            let name = plan.model["services"]
                .as_object()
                .and_then(|items| items.iter().find(|(_, s)| s["image"] == *image))
                .map(|(name, _)| name.as_str())
                .unwrap_or("build");
            let images = crate::connections::registry::bases(&read_limited(&path, 256 * 1024)?);
            if !images.is_empty() {
                bases.insert(name, images);
            }
        }
        result["base_images"] = json!(bases);
        deploy_review::attach(&mut result, root, cfg, Some(&bytes), Some(&base))?;
    }
    Ok(result)
}
#[derive(Default)]
struct GitReview<'a> {
    checked: Option<(&'a Deployment, &'a str)>,
    expected_revision: Option<&'a str>,
    baseline: Option<&'a Deployment>,
    previous: Option<&'a Deployment>,
    reviewed_builds: Option<&'a str>,
    local: Option<deploy_review::Files>,
}

async fn stage(
    root: &Path,
    cfg: Config,
    previous: Option<String>,
    preview: Option<&str>,
    images: Option<&crate::versions::Reviewed>,
    git: GitReview<'_>,
) -> Result<Deployment> {
    let id = cfg.runtime();
    let dir = state_dir(root, &cfg.id());
    fs::create_dir_all(&dir)?;
    let method = match cfg.method {
        Method::Docker => "docker",
        Method::Compose => "compose",
        Method::Systemd => "systemd",
    };
    write_atomic(&dir.join("owner"), format!("{}\n{method}", cfg.id()), 0o600)?;
    mkdir(Path::new(APPS), 0o711)?;
    let base = Path::new(APPS).join(&id);
    mkdir(&base, 0o711)?;
    let mut item = Deployment {
        config: cfg,
        runtime: Runtime {
            release: uuid::Uuid::new_v4().simple().to_string(),
            previous,
            changed: now(),
            ..Default::default()
        },
    };
    let work = release_dir(&item);
    let meta = control_dir(root, &item);
    fs::create_dir(&meta)?;
    fs::create_dir(&work)?;
    let (uid, created) = user(&id).await?;
    if created {
        write_atomic(&dir.join("account.uid"), uid.to_string(), 0o600)?;
    }
    fs::set_permissions(&work, fs::Permissions::from_mode(0o700))?;
    std::os::unix::fs::chown(&work, Some(uid), None)?;
    let c = &item.config;
    let mut confirmed = None;
    if !c.repo.is_empty() {
        let access = crate::connections::git_for(root, &c.connections.git, &c.project, &c.repo)?;
        item.runtime.revision = clone_git(&c.repo, &c.branch, &work, &id, access.as_ref()).await?;
        // Compare immediately after checkout, before any build or report.
        if let Some(revision) = git.expected_revision.filter(|s| !s.is_empty()) {
            ensure!(
                item.runtime.revision.eq_ignore_ascii_case(revision),
                crate::language::Msg("server.deploy.branch_changed")
            );
        }
        // Never fail deployment solely because its optional report is unavailable.
        let _ = crate::dependencies::capture(&item, &meta);
        if c.template == "plainstats" {
            ensure!(
                item.runtime.revision == crate::templates::PLAINSTATS_COMMIT,
                crate::language::Msg("server.deploy.plainstats")
            );
        }
        if let Some((old, check)) = git.checked {
            ensure!(
                crate::versions::git_check(old, &item.runtime.revision) == check,
                crate::language::Msg("server.deploy.ref_changed")
            );
        }
        if c.template.is_empty() {
            let files = deploy_review::git_files(c, &working_dir(&item)?)?;
            deploy_review::verify_builds(&files, preview, git.reviewed_builds, false)?;
            confirmed = deploy_review::verify_files(root, git.baseline, &files)?;
            ensure!(
                preview.is_none() || confirmed.is_none() || preview == confirmed.as_deref(),
                crate::language::Msg("server.ops.compose_changed")
            );
            item.runtime.build_inputs = files.builds;
        }
    } else if let Some(files) = git.local {
        confirmed = files.compose;
        item.runtime.build_inputs = files.builds;
    }
    if c.method == Method::Systemd {
        if crate::code_profiles::needs_file_server(c) {
            crate::routes::provision(root)
                .await
                .map_err(|e| crate::language::Msg("server.deploy.static_server").because(e))?;
        }
        if c.repo.is_empty() {
            let src = inside(Path::new(SOURCES), &c.source)?;
            ensure!(
                fs::symlink_metadata(&src)?.is_file(),
                crate::language::Msg("server.deploy.binary")
            );
            // Copy as the project user. A workload cannot redirect a root write through a link.
            job(
                &id,
                &work,
                "/usr/bin/install",
                &[
                    "-m",
                    "0500",
                    "--",
                    src.to_str()
                        .ok_or(crate::language::Msg("server.deploy.file"))?,
                    "./app",
                ],
                120,
            )
            .await?;
        }
        let cwd = working_dir(&item)?;
        if !c.build.is_empty() {
            job(&id, &cwd, "/bin/sh", &["-ec", &c.build], 600)
                .await
                .map_err(|e| crate::language::Msg("server.deploy.build_failed").because(e))?;
        }
        let start = if !c.start.trim().is_empty() {
            c.start.clone()
        } else if c.repo.is_empty() {
            "exec ./app".into()
        } else {
            ensure!(
                inside(&cwd, &c.source)?.is_file(),
                crate::language::Msg("server.deploy.program_missing")
            );
            format!("exec ./{}", c.source)
        };
        write_atomic(&meta.join("command"), start, 0o600)?;
    } else {
        crate::containers::prepare(
            root,
            &mut item,
            preview.or(confirmed.as_deref()),
            images,
            git.previous.or(git.baseline),
        )
        .await?;
    }
    item.config.connections.forget_once();
    if item.config.version.is_empty() {
        item.config.version = if item.runtime.revision.len() >= 12 {
            item.runtime.revision[..12].to_owned()
        } else {
            item.runtime.release[..12].to_owned()
        };
    }
    Ok(item)
}
fn native_unit(item: &Deployment) -> String {
    item.config.runtime() + ".service"
}
fn unit_file(item: &Deployment) -> PathBuf {
    #[cfg(test)]
    if let Ok(path) = lifecycle_tests::SANDBOX.try_with(|dir| dir.join(native_unit(item))) {
        return path;
    }
    Path::new("/etc/systemd/system").join(native_unit(item))
}
fn systemctl() -> tokio::process::Command {
    #[cfg(test)]
    if let Ok(cmd) = lifecycle_tests::SANDBOX.try_with(|dir| {
        let mut cmd = program("/bin/sh");
        cmd.arg(dir.join("systemctl.sh")).env("FIXTURE", dir);
        cmd
    }) {
        return cmd;
    }
    program("/usr/bin/systemctl")
}
const HEADER: &str = "# Managed by Arivo\n";
fn check_unit(path: &Path) -> Result<()> {
    if path.exists() {
        ensure!(
            fs::read_to_string(path)?.starts_with(HEADER),
            crate::language::Msg("server.deploy.service_exists")
        )
    }
    Ok(())
}
fn systemd_environment(c: &Config) -> String {
    let mut vars = c.env.clone();
    if c.direct && c.port != 0 {
        vars.insert(
            "HOST".into(),
            if c.direct_public {
                "0.0.0.0"
            } else {
                "127.0.0.1"
            }
            .into(),
        );
        vars.insert("PORT".into(), c.port.to_string());
    } else if c.port != 0 {
        vars.entry("PORT".into())
            .or_insert_with(|| c.port.to_string());
    }
    vars.iter()
        .map(|(k, v)| {
            format!(
                "{k}=\"{}\"\n",
                v.replace('\\', "\\\\")
                    .replace('"', "\\\"")
                    .replace('$', "\\$")
                    .replace('\u{60}', "\\\u{60}")
            )
        })
        .collect()
}
async fn native_start(root: &Path, item: &mut Deployment) -> Result<()> {
    let meta = control_dir(root, item);
    let unit = native_unit(item);
    let path = unit_file(item);
    check_unit(&path)?;
    let c = &item.config;
    if c.port != 0 {
        let host = if c.direct_public {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        std::net::TcpListener::bind((host, c.port)).map_err(|e| {
            crate::language::Text {
                key: "server.checks.app_busy",
                args: json!({"port":c.port.to_string()}),
            }
            .because(e)
        })?;
    }
    let cwd = working_dir(item)?;
    let account = c.runtime();
    let env = meta.join("environment");
    write_atomic(&env, systemd_environment(c), 0o600)?;
    let script = String::from_utf8(fs::read(meta.join("command"))?)?;
    // Keep the command outside the project-controlled working tree.
    let commands = Path::new(APPS)
        .join(&account)
        .join(format!("{}.sh", item.runtime.release));
    write_atomic(&commands, &script, 0o644)?;
    let restart = match c.restart.as_str() {
        "no" => "no",
        "always" => "always",
        _ => "on-failure",
    };
    let mut contents = format!(
        "{HEADER}[Unit]
Description=Arivo application {account}
After=network.target
[Service]
User={account}
Group={account}
WorkingDirectory={}
ExecStart=/bin/sh {}
EnvironmentFile={}
Restart={restart}
RestartSec=3
TimeoutStopSec=15
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
CapabilityBoundingSet=
StateDirectory={account}
StateDirectoryMode=0700
ReadWritePaths={}
TasksMax=256
LimitCORE=0
UMask=0077
",
        cwd.display(),
        commands.display(),
        env.display(),
        release_dir(item).display()
    );
    if c.memory > 0 {
        contents.push_str(&format!("MemoryMax={}M\n", c.memory))
    }
    if c.cpu > 0. {
        contents.push_str(&format!("CPUQuota={:.0}%\n", c.cpu * 100.))
    }
    contents.push_str("[Install]\nWantedBy=multi-user.target\n");
    item.runtime.targets = vec![format!("systemd:{unit}")];
    item.runtime.primary = item.runtime.targets.first().cloned();
    item.runtime.endpoint = (c.port != 0).then(|| format!("127.0.0.1:{}", c.port));
    native_activation::begin(root, item, &path, &contents, &script)?;
    write_atomic(&path, contents, 0o644)?;
    for args in [
        vec!["daemon-reload"],
        vec!["enable", &unit],
        vec!["restart", &unit],
    ] {
        output(program("/usr/bin/systemctl").args(args), 60, 8192).await?;
    }
    Ok(())
}

async fn stop(root: &Path, item: &Deployment, disable: bool) -> Result<()> {
    if item.config.method == Method::Systemd {
        check_unit(&unit_file(item))?;
        let unit = native_unit(item);
        let mut cmd = systemctl();
        if disable {
            cmd.args(["disable", "--now", &unit]);
        } else {
            cmd.args(["stop", &unit]);
        }
        output(&mut cmd, 60, 8192).await?;
    } else {
        crate::containers::stop(root, item).await?;
    }
    Ok(())
}
async fn start(root: &Path, item: &mut Deployment) -> Result<()> {
    if item.config.method == Method::Systemd {
        native_start(root, item).await?
    } else {
        crate::containers::start(root, item).await?
    }
    tokio::time::sleep(Duration::from_millis(650)).await;
    verify_running(item).await?;
    item.runtime.running = true;
    item.runtime.changed = now();
    Ok(())
}
async fn verify_native_port(config: &Config) -> Result<()> {
    let port = config.port;
    let unit = config.runtime() + ".service";
    let bound = format!(":{port}");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
    loop {
        let raw = output(
            program("/usr/bin/ss").args(["-H", "-ltnp", "sport", "=", &bound]),
            3,
            65536,
        )
        .await?;
        let mut found = false;
        for row in std::str::from_utf8(&raw)?.lines() {
            let addr = row
                .split_ascii_whitespace()
                .nth(3)
                .ok_or(crate::language::Msg("server.deploy.tcp"))?;
            if !config.direct_public {
                ensure!(
                    addr.starts_with("127.0.0.1:") || addr.starts_with("[::1]:"),
                    crate::language::Text {
                        key: "server.checks.outside",
                        args: serde_json::json!({"port": port.to_string()})
                    }
                );
            }
            let expected = if config.direct_public {
                "0.0.0.0:"
            } else {
                "127.0.0.1:"
            };
            if addr.starts_with(expected) {
                let owner = row
                    .split("pid=")
                    .skip(1)
                    .filter_map(|s| s.split_once(',')?.0.parse::<u32>().ok())
                    .any(|pid| {
                        fs::read_to_string(format!("/proc/{pid}/cgroup")).is_ok_and(|groups| {
                            groups
                                .lines()
                                .any(|g| g.split('/').any(|entry| entry == unit))
                        })
                    });
                ensure!(
                    owner,
                    crate::language::Text {
                        key: "server.checks.owner",
                        args: serde_json::json!({"port": port.to_string()})
                    }
                );
                found = true;
            }
        }
        if found {
            return Ok(());
        }
        ensure!(
            tokio::time::Instant::now() < deadline,
            crate::language::Text {
                key: "server.checks.not_open",
                args: serde_json::json!({"port": port.to_string()})
            }
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The executor owns the live manifests and the route table. Compare both
/// under deployment.lock, including same-release address edits.
pub(crate) async fn verify_release(
    root: &Path,
    id: &str,
    release: &str,
    expected: &str,
) -> Result<Value> {
    let _hold = lock(root)?;
    let item = active(root, id)?;
    ensure!(
        item.runtime.running
            && item.runtime.release == release
            && item.config_version() == expected,
        crate::language::Msg("server.deploy.changed")
    );
    ensure!(
        !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
        crate::language::Msg("server.deploy.publish_unconfirmed")
    );
    let cfg = &item.config;
    ensure!(
        cfg.method == Method::Systemd || !item.runtime.targets.is_empty(),
        crate::language::Msg("server.deploy.confirmed_containers")
    );
    verify_running(&item).await?;
    let mut external = Vec::new();
    let listener = (cfg.publish != 0 && !cfg.direct_public).then(|| format!(":{}", cfg.publish));
    let published =
        !cfg.domains.is_empty() || cfg.publish != 0 || cfg.ports.iter().any(|p| p.public);
    if cfg.method == Method::Systemd {
        // An active worker can be running an entirely different ExecStart.
        ensure!(
            native_state(root, &item).await?,
            crate::language::Msg("server.deploy.service_down")
        );
    } else {
        // A running process with a recycled name is not proof of the release.
        // Match every image and owner, including workers with no listeners.
        let mut observed = item.clone();
        let state = crate::containers::recovery::inspect(root, &mut observed).await?;
        ensure!(
            state.complete
                && observed.runtime.targets.len() == item.runtime.targets.len()
                && observed
                    .runtime
                    .targets
                    .iter()
                    .all(|t| item.runtime.targets.contains(t)),
            crate::language::Msg("server.deploy.stopped_containers")
        );
        state.verify_ports(&observed).await?;
        if published {
            crate::containers::resolve_endpoints(&mut observed).await?;
            ensure!(
                observed.runtime.endpoint == item.runtime.endpoint
                    && observed.runtime.path_targets == item.runtime.path_targets,
                crate::language::Msg("server.deploy.addresses_changed")
            );
        }
    }
    if !cfg.domains.is_empty() || listener.is_some() {
        let endpoint = item
            .runtime
            .endpoint
            .as_ref()
            .ok_or(crate::language::Msg("server.gateway.address_missing"))?;
        let table = crate::routes::list(root)?;
        let mut managed = false;
        for key in cfg.domains.iter().chain(listener.iter()) {
            let route = table
                .get(key)
                .ok_or(crate::language::Msg("server.deploy.destination_missing"))?;
            let redirect = cfg
                .domains
                .first()
                .filter(|first| cfg.redirect_aliases && *first != key && !key.starts_with(':'));
            ensure!(
                route.enabled
                    && !route.tcp
                    && route.host == *key
                    && route.instance == id
                    && route.target == *endpoint
                    && route.paths == item.runtime.path_targets
                    && route.redirect_to.as_ref() == redirect
                    && (!key.starts_with(':') || !route.external),
                crate::language::Msg("server.deploy.route_disabled")
            );
            if route.external {
                external.push(key.as_str());
            } else {
                managed = true;
            }
        }
        if managed {
            crate::gateway::verify(root, crate::gateway::engine(root)?, &table, false).await?;
        }
    }
    if cfg.template == "headscale" {
        crate::network_templates::https(root, cfg).await?;
    }
    let stamp = digest(serde_json::to_vec(&(
        expected,
        item.runtime.changed,
        &item.runtime.endpoint,
        &item.runtime.path_targets,
        &external,
    ))?);
    Ok(
        json!({"verified":true,"external":external,"publication":stamp,
        "systemd_verified": cfg.method == Method::Systemd,
        "images_verified": cfg.method != Method::Systemd, "bindings_verified":cfg.method != Method::Systemd}),
    )
}

pub async fn verify_running(item: &Deployment) -> Result<()> {
    if item.config.method == Method::Systemd {
        output(
            systemctl().args(["is-active", "--quiet", &native_unit(item)]),
            6,
            128,
        )
        .await
        .map_err(|e| crate::language::Msg("server.deploy.service_failed").because(e))?;
    } else {
        crate::containers::probe(item).await?
    }
    if item.config.direct && item.config.method == Method::Systemd && item.config.port > 0 {
        verify_native_port(&item.config).await?;
    }
    if !item.config.health.is_empty() {
        let endpoint = item
            .runtime
            .endpoint
            .as_ref()
            .ok_or(crate::language::Msg("server.deploy.http_target"))?;
        application_http(endpoint, &item.config.health).await?;
    }
    Ok(())
}

// The live release and a trial recovery must agree on both status codes
// and cold-start retries. A redirect to a sign-in page does not prove health.
pub(crate) async fn application_http(endpoint: &str, health: &str) -> Result<()> {
    let url = format!("http://{endpoint}{health}");
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    for _ in 0..12 {
        if client
            .get(&url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(650)).await;
    }
    bail!(crate::language::Msg("server.deploy.http_check"))
}
fn check_launch(root: &Path, item: &Deployment) -> Result<()> {
    check_launch_files(root, item)?;
    crate::routes::check_addresses(root, &item.config)
}

fn check_launch_files(root: &Path, item: &Deployment) -> Result<()> {
    ensure!(
        !state_dir(root, &item.config.id())
            .join(native_activation::PENDING)
            .try_exists()?,
        crate::language::Msg("server.deploy.interrupted")
    );
    if item.config.method == Method::Compose {
        // Old releases may predate the one-shot service check. Do not stop a
        // working release before validating the model chosen for rollback.
        let file = control_dir(root, item).join("compose.json");
        let model: Value = serde_json::from_slice(&read_limited(&file, 1024 * 1024)?)?;
        let services = model["services"]
            .as_object()
            .ok_or(crate::language::Msg("server.ops.compose_services"))?;
        crate::compose::check_dependencies(services)?;
        ensure!(
            services
                .get(&item.config.service)
                .is_some_and(Value::is_object),
            crate::language::Msg("server.ops.main_service")
        );
        for path in &item.config.paths {
            ensure!(
                services.get(&path.service).is_some_and(Value::is_object),
                crate::language::Text {
                    key: "server.checks.route",
                    args: serde_json::json!({"service": path.service.to_string(),"path": path.prefix.to_string()})
                }
            );
        }
    }
    Ok(())
}

async fn process_running(item: &Deployment) -> Result<bool> {
    if item.config.method == Method::Systemd {
        let path = unit_file(item);
        check_unit(&path)?;
        if path.try_exists()? {
            let unit = String::from_utf8(read_limited(&path, 128 * 1024)?)?;
            ensure!(
                native_activation::selected(&unit, &item.config.runtime())? == item.runtime.release,
                crate::language::Msg("server.deploy.wrong_release")
            );
        }
        let state = output(
            systemctl().args([
                "show",
                "--property=ActiveState",
                "--value",
                &native_unit(item),
            ]),
            6,
            128,
        )
        .await?;
        return Ok(String::from_utf8(state)?.trim() == "active");
    }
    crate::containers::running(item).await
}

fn mark_launch(item: &mut Deployment, replacement: bool) {
    item.runtime.running = false;
    item.runtime.publication_pending = true;
    item.runtime.recovery = if replacement { "replace" } else { "start" }.into();
    item.runtime.targets.clear();
    item.runtime.primary = None;
    item.runtime.endpoint = None;
    item.runtime.path_targets.clear();
    item.runtime.tcp_targets.clear();
    item.runtime.changed = now();
}

fn record_launch(root: &Path, item: &Deployment, stopped: Option<&Deployment>) -> Result<()> {
    let path = state_dir(root, &item.config.id()).join("active.json");
    let replacement = stopped.is_some_and(|old| old.runtime.release != item.runtime.release);
    if let Some(old) = stopped {
        // The stopped release retains its own immutable image receipts and
        // manifest. active.json must name the candidate before Docker can
        // reuse any name, even if its first response is never delivered.
        let predecessor = if replacement {
            Some(&old.runtime.release)
        } else {
            // A restart or a port change keeps its real rollback target.
            old.runtime.previous.as_ref()
        };
        ensure!(
            !old.runtime.running
                && !old.runtime.publication_pending
                && item.runtime.previous.as_ref() == predecessor
                && predecessor != Some(&item.runtime.release)
                && old.config.id() == item.config.id(),
            crate::language::Msg("server.deploy.previous")
        );
    } else {
        ensure!(
            !path.try_exists()?,
            crate::language::Msg("server.deploy.exists")
        );
    }
    let mut pending = item.clone();
    mark_launch(&mut pending, replacement);
    // Both the deployment index and cleanup already honour this private,
    // durable receipt. Do not remove any earlier tombstone until commit.
    write_atomic(&path, serde_json::to_vec(&pending)?, 0o600)
}

// The unprivileged panel cannot vouch for a log source. Derive a candidate
// from the live ID, then cross-check the executor's private release record.
// A name, a label, or a link to an external Compose project is not a grant.
pub(crate) async fn app_log(root: &Path, target: &str) -> Result<()> {
    const DENIED: crate::language::Msg = crate::language::Msg("server.deploy.log_denied");
    let (source, _) = crate::broker::log_window(target)?;
    if let Some(id) = source.strip_prefix("build:") {
        let (project, instance) = id.split_once(':').ok_or(DENIED)?;
        crate::util::ident(project)?;
        crate::util::ident(instance)?;
        let item = active(root, id)?;
        ensure!(
            item.config.method != Method::Systemd && !item.runtime.launch_unverified(),
            DENIED
        );
        return Ok(());
    }
    let (kind, id) = crate::broker::unit(source)?;
    let (owner, target) = if kind == "docker" {
        ensure!(crate::docker_inventory::valid_id(id), DENIED);
        let row=output(crate::containers::docker().args(["container","inspect","--format",
            r#"[{{json .Id}},{{json .Name}},{{json (index .Config.Labels "io.arivo.instance")}}]"#,"--",id]),8,2048).await?;
        let [actual, name, label]: [String; 3] = serde_json::from_slice(&row)?;
        ensure!(actual == id, DENIED);
        let name = crate::util::docker_name(name.strip_prefix('/').ok_or(DENIED)?)?;
        (label, format!("docker:{name}"))
    } else {
        (
            id.strip_suffix(".service").ok_or(DENIED)?.to_owned(),
            source.to_owned(),
        )
    };
    ensure!(
        owner
            .strip_prefix("arivo-")
            .is_some_and(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        DENIED
    );
    let path = root.join("instances").join(&owner).join("active.json");
    let before = read_limited(&path, 1024 * 1024)?;
    let mut item: Deployment = serde_json::from_slice(&before)?;
    ensure!(
        item.config.runtime() == owner
            && item.runtime.targets.contains(&target)
            && !item.runtime.launch_unverified()
            && !item.runtime.publication_pending
            && item.runtime.recovery.is_empty(),
        DENIED
    );
    if kind == "docker" {
        let live = crate::containers::recovery::inspect(root, &mut item).await?;
        ensure!(
            live.ids.iter().any(|v| v == id) && item.runtime.targets.contains(&target),
            DENIED
        );
    } else {
        ensure!(item.config.method == Method::Systemd, DENIED);
        native_state(root, &item).await?;
    }
    ensure!(read_limited(&path, 1024 * 1024)? == before, DENIED);
    Ok(())
}

async fn native_state(root: &Path, item: &Deployment) -> Result<bool> {
    let unit = unit_file(item);
    let key = item.config.runtime();
    let contents = String::from_utf8(read_limited(&unit, 128 * 1024)?)?;
    let selected = native_activation::selected(&contents, &key)?;
    ensure!(
        selected == item.runtime.release
            && read_limited(&release_dir(item).with_extension("sh"), 8192)?
                == read_limited(&control_dir(root, item).join("command"), 8192)?,
        crate::language::Msg("server.deploy.unit_mismatch")
    );
    let report=output(systemctl().args([
        "show","--no-pager","--property=FragmentPath,LoadState,NeedDaemonReload,ActiveState,MainPID,UnitFileState,DropInPaths,ExecStart",
        "--",&native_unit(item)
    ]),10,32768).await?;
    native_activation::observed(&String::from_utf8(report)?, &unit, &key, &selected)
}

async fn reconcile(root: &Path, mut item: Deployment) -> Result<Value> {
    ensure!(
        item.runtime.publication_pending,
        crate::language::Msg("server.deploy.no_reconcile")
    );
    let id = item.config.id();
    crate::routes::suspend_for_removal(root, &id, crate::routes::apply).await?;
    let observed = if item.config.method == Method::Systemd {
        item.runtime.running = native_state(root, &item).await?;
        None
    } else {
        let state = crate::containers::recovery::inspect(root, &mut item).await?;
        if !state.complete && !state.ids.is_empty() {
            save(root, &item)?;
            bail!(crate::language::Msg("server.deploy.partial"));
        }
        Some(state)
    };
    if item.runtime.running {
        if let Some(state) = &observed {
            check_launch_files(root, &item)?;
            crate::routes::check_recovered(root, &item, state).await?;
            crate::containers::resolve_endpoints(&mut item).await?;
        } else {
            check_launch(root, &item)?;
        }
        verify_running(&item).await?;
        if let Some(before) = observed {
            let mut actual = item.clone();
            let state = crate::containers::recovery::inspect(root, &mut actual).await?;
            ensure!(
                state.complete && state.ids == before.ids,
                crate::language::Msg("server.deploy.containers")
            );
            state.verify_ports(&actual).await?;
            crate::containers::resolve_endpoints(&mut actual).await?;
            ensure!(
                actual.runtime == item.runtime,
                crate::language::Msg("server.deploy.addresses")
            );
        } else {
            ensure!(
                native_state(root, &item).await?,
                crate::language::Msg("server.deploy.stopped")
            );
        }
    }
    finish_recovery(root, &mut item).await?;
    Ok(json!(item))
}

async fn finish_recovery(root: &Path, item: &mut Deployment) -> Result<()> {
    let pending = item.runtime.launch_unverified();
    item.runtime.publication_pending = false;
    item.runtime.recovery.clear();
    item.runtime.changed = now();
    if !item.runtime.running && !pending {
        return save(root, item);
    }
    // The disabled routes can still belong to the previous release. Keep
    // the pending receipt until the new reservations and manifest agree.
    let before = active(root, &item.config.id())?;
    crate::routes::update(root, item, || {
        if let Err(error) = save(root, item) {
            save(root, &before)?;
            return Err(error);
        }
        Ok(())
    })
    .await
}

async fn quiesce(root: &Path, item: &mut Deployment, disable: bool) -> Result<()> {
    crate::template_update::check_immich_storage(root, item)?;
    // Withdraw the address while it still belongs to this process. A failed
    // restart must never route to the next tenant of a recycled container IP.
    let id = item.config.id();
    let withdraw = crate::routes::list(root)?
        .values()
        .any(|r| crate::bindings::belongs_to(r, &id))
        && !item.runtime.launch_unverified();
    if withdraw && !item.runtime.publication_pending {
        // A crash between proxy reload and Stop cannot be mistaken for a
        // complete publication by the next background inventory.
        item.runtime.publication_pending = true;
        item.runtime.recovery = "publication".into();
        item.runtime.changed = now();
        save(root, item)?;
    }
    crate::routes::suspend_for_removal(root, &id, crate::routes::apply).await?;
    if withdraw {
        item.runtime.recovery = "stop".into();
        save(root, item)?;
    }
    if let Err(failure) = stop(root, item, disable).await {
        if withdraw {
            return Err(crate::language::Msg("server.deploy.unpublished").because(failure));
        }
        return Err(failure);
    }
    item.runtime.running = false;
    finish_recovery(root, item).await
}

async fn activate(root: &Path, item: &mut Deployment) -> Result<()> {
    item.runtime.running = false;
    item.runtime.publication_pending = false;
    item.runtime.recovery.clear();
    start(root, item).await?;
    if crate::template_tags::catalog_only(&item.config.template).is_none() {
        let current = crate::template_update::saved_images(root, item)?;
        crate::containers::verify_template_images(item, &current).await?;
    }
    crate::routes::update(root, item, || save(root, item)).await?;
    if native_activation::committed(root, item).is_err() {
        // The live release and its routes are committed. A stale receipt
        // is reconciled from active.json, never by starting a second copy.
        eprintln!(
            "Arivo · {}",
            crate::language::Msg("server.deployment.marker")
        );
    }
    Ok(())
}

async fn compensate(
    root: &Path,
    item: &mut Deployment,
    stopped: Option<&Deployment>,
) -> Result<()> {
    let unconfirmed = item.config.method != Method::Systemd;
    let replacement = stopped.is_some_and(|old| old.runtime.release != item.runtime.release);
    if unconfirmed {
        // With a lost run/up response there may be no registered targets.
        // Discover the candidate by its immutable release and image instead.
        mark_launch(item, replacement);
    }
    if let Err(failure) = stop(root, item, true).await {
        if unconfirmed {
            let _ = crate::containers::recovery::inspect(root, item).await;
            save(root, item)
                .map_err(|e| crate::language::Msg("server.deploy.launch_record").because(e))?;
            let message = if replacement {
                crate::language::Msg("server.deployment.replacement")
            } else if stopped.is_some() {
                crate::language::Msg("server.deployment.interrupted")
            } else {
                crate::language::Msg("server.deployment.first")
            };
            return Err(message.because(failure));
        }
        // Never start a second release if the first might still be running.
        // Leave an independently verified process addressable by Stop, while
        // keeping its routes offline until an explicit, successful activation.
        if process_running(item)
            .await
            .map_err(|e| crate::language::Msg("server.deploy.stop_service").because(e))?
        {
            item.runtime.running = true;
            item.runtime.publication_pending = true;
            item.runtime.recovery = "publication".into();
            item.runtime.changed = now();
            save(root, item)
                .map_err(|e| crate::language::Msg("server.deploy.state_write").because(e))?;
            bail!(crate::language::Msg("server.deploy.still_running"));
        }
        return Err(crate::language::Msg("server.deploy.stop_unconfirmed").because(failure));
    }
    native_activation::cancel(root, item).await?;
    // A final directory sync may fail after active.json was renamed.
    if let Some(old) = stopped {
        save(root, old)?;
    } else if unconfirmed {
        let dir = state_dir(root, &item.config.id());
        ensure!(
            active(root, &item.config.id())?.runtime.release == item.runtime.release,
            crate::language::Msg("server.deploy.interrupted_changed")
        );
        fs::remove_file(dir.join("active.json"))?;
        fs::File::open(dir)?.sync_all()?;
    } else if state_dir(root, &item.config.id())
        .join("active.json")
        .try_exists()?
    {
        item.runtime.running = false;
        save(root, item)?;
    }
    Ok(())
}

async fn switch(root: &Path, item: Deployment, previous: Option<Deployment>) -> Result<Deployment> {
    transition(root, item, previous, true).await
}

async fn transition(
    root: &Path,
    mut item: Deployment,
    mut previous: Option<Deployment>,
    restore_previous: bool,
) -> Result<Deployment> {
    ensure!(
        !previous
            .as_ref()
            .is_some_and(|p| p.runtime.publication_pending),
        crate::language::Msg("server.deploy.reconcile")
    );
    crate::template_update::check_immich_storage(root, &item)?;
    check_launch(root, &item)?;
    if crate::template_tags::catalog_only(&item.config.template).is_none() {
        crate::containers::preflight_images(root, &item).await?;
    }
    let restore = restore_previous
        && previous
            .as_ref()
            .is_some_and(|p| p.runtime.running && !p.runtime.publication_pending);
    if let Some(old) = &mut previous {
        // A deployment or rollback changes the release, not the instance
        // that was approved for scheduled backups. A new install has no old.
        if item.config.method == Method::Compose && item.runtime.release != old.runtime.release {
            item.runtime.lineage = old.runtime.lineage().to_owned();
        }
        quiesce(root, old, false)
            .await
            .map_err(|e| crate::language::Msg("server.deploy.stop_old").because(e))?;
    }
    if item.config.method != Method::Systemd {
        record_launch(root, &item, previous.as_ref())?;
    }
    if let Err(error) = activate(root, &mut item).await {
        compensate(root, &mut item, previous.as_ref()).await?;
        if restore && let Some(old) = previous {
            check_launch(root, &old)
                .map_err(|e| crate::language::Msg("server.deploy.restore_check").because(e))?;
            let mut recovery = old.clone();
            if recovery.config.method != Method::Systemd {
                record_launch(root, &recovery, Some(&old))?;
            }
            if let Err(retry) = activate(root, &mut recovery).await {
                compensate(root, &mut recovery, Some(&old)).await?;
                return Err(crate::language::Msg("server.deploy.restore_failed").because(retry));
            }
            bail!(crate::language::Text {
                key: "server.detail.release",
                args: serde_json::json!({"error": crate::problem::detail(&error)})
            })
        }
        return Err(error);
    }
    if previous
        .as_ref()
        .is_some_and(|old| old.config.direct_public && old.config.publish != item.config.publish)
    {
        crate::routes::firewall::after_direct_change(root).await;
    }
    Ok(item)
}

pub fn check_destination(root: &Path, cfg: &Config) -> Result<()> {
    cfg.validate()?;
    crate::uninstall::check_reuse(root, cfg, true)?;
    ensure!(
        !state_dir(root, &cfg.id()).join("active.json").exists(),
        crate::language::Msg("server.deploy.exists")
    );
    if cfg.repo.is_empty() && cfg.method == Method::Systemd {
        crate::sources::check_binary(&cfg.source)?;
    }
    crate::routes::check_addresses(root, cfg)
}

pub(crate) struct Launch<'a> {
    pub manual_create: bool,
    pub automatic_from: Option<&'a str>,
    pub guard_launch: bool,
    pub reviewed_builds: Option<&'a str>,
    pub expected_config: Option<&'a str>,
    pub reviewed_state: Option<&'a str>,
}

impl Launch<'_> {
    fn fresh_name(&self, cfg: &Config, create: Option<&str>, check: Option<&str>) -> Result<bool> {
        // A first owner deployment can reuse its retained data. Group placement,
        // a webhook and an approved remote request still require a fresh name.
        ensure!(
            !self.manual_create
                || (!self.guard_launch
                    && self.automatic_from.is_none()
                    && !cfg.automatic
                    && !cfg.repo.is_empty()
                    && create.is_some_and(commit_id)
                    && check.is_none()),
            crate::language::Msg("server.deploy.first_commit")
        );
        Ok(create.is_some() && !self.manual_create)
    }
}

fn preserve_template(previous: &Deployment, cfg: &mut Config) -> Result<()> {
    let old = &previous.config;
    ensure!(
        cfg.template == old.template && cfg.image_tag == old.image_tag,
        crate::language::Msg("server.deploy.template_comparison")
    );
    if let Some(source) = &old.installed_source {
        ensure!(
            cfg.recipe.is_none(),
            crate::language::Msg("server.deploy.template_revision")
        );
        cfg.template_hash.clone_from(&old.template_hash);
        crate::recipes::use_installed(cfg, source)?;
    }
    Ok(())
}

pub async fn deploy(
    root: &Path,
    mut cfg: Config,
    preview: Option<&str>,
    check: Option<&str>,
    create: Option<&str>,
    launch: Launch<'_>,
) -> Result<Value> {
    let _lock = lock(root)?;
    configure_access(root, &mut cfg)?;
    let fresh_name = launch.fresh_name(&cfg, create, check)?;
    let Launch {
        manual_create: _,
        automatic_from,
        guard_launch,
        reviewed_builds,
        expected_config,
        reviewed_state,
    } = launch;
    // The executor lock is the final authority. Check before consuming
    // credentials, preparing mutable images or stopping any release.
    let old = if state_dir(root, &cfg.id())
        .join("active.json")
        .try_exists()?
    {
        Some(active(root, &cfg.id())?)
    } else {
        None
    };
    ensure!(
        old.as_ref().map(Deployment::config_version).as_deref() == expected_config,
        crate::deploy::STALE_CONFIG
    );
    ensure!(
        !old.as_ref()
            .is_some_and(|item| item.runtime.publication_pending),
        crate::language::Msg("server.deploy.pending")
    );
    let checked_state = launch_state::verify(root, old.as_ref(), reviewed_state).await?;
    let local = if cfg.method == Method::Compose
        && cfg.template.is_empty()
        && cfg.repo.is_empty()
        && cfg.compose_yaml.is_empty()
    {
        let files = deploy_review::git_files(&cfg, Path::new(SOURCES))?;
        deploy_review::verify_builds(&files, preview, reviewed_builds, true)?;
        Some(files)
    } else {
        None
    };
    let _one_time = crate::connections::Once::take(root, &cfg)?;
    if !cfg.compose_yaml.is_empty() {
        ensure!(
            preview == Some(digest(&cfg.compose_yaml).as_str()) || check.is_some(),
            crate::language::Msg("server.ops.compose_changed")
        );
    }
    if let Some(previous) = &old
        && !previous.config.template.is_empty()
    {
        crate::template_update::check_immich_storage(root, previous)?;
        preserve_template(previous, &mut cfg)?;
        ensure!(
            check.is_none(),
            crate::language::Msg("server.deploy.template_comparison")
        );
    }
    if !cfg.template.is_empty() {
        crate::templates::check_host(&cfg)?;
        let source = crate::recipes::bytes(&cfg)?.into_owned();
        crate::templates::check_inputs(&cfg, &source)?;
        cfg.template_hash = digest(&source);
        ensure!(
            preview.is_some() || check.is_some(),
            crate::language::Msg("server.deploy.template_settings")
        );
        cfg.version = crate::recipes::meta(&cfg)?.version;
    }
    if create.is_some() {
        ensure!(old.is_none(), crate::language::Msg("server.deploy.exists"));
    }
    let retained = if old.is_none() {
        let data = crate::uninstall::check_reuse(root, &cfg, fresh_name)?;
        if cfg.method == Method::Compose {
            crate::uninstall::check_retained_volumes(root, &cfg).await?;
        }
        data
    } else {
        None
    };
    if let Some(prev) = &old {
        ensure!(
            prev.config.template_hash.is_empty() || prev.config.template_hash == cfg.template_hash,
            crate::language::Msg("server.deploy.template_revision")
        );
        ensure!(
            prev.config.method == cfg.method && prev.config.template == cfg.template,
            crate::language::Msg("server.deploy.launch_method")
        )
    }
    crate::routes::check_addresses(root, &cfg)?;
    let (_, _, free, _) = crate::metrics::space(root)?;
    ensure!(
        free > 100 * 1024 * 1024,
        crate::language::Msg("server.deploy.space")
    );
    let reviewed = if let Some(token) = check {
        Some((
            old.as_ref()
                .ok_or(crate::language::Msg("server.deploy.gone"))?,
            token,
        ))
    } else {
        None
    };
    let automatic = automatic_from.map(|id| active(root, id)).transpose()?;
    if let Some(prior) = &automatic {
        // The checkout below rechecks this same revision after cloning.
        // Never accept a tag that happens to match a deleted branch's name.
        let auth =
            crate::connections::git_for(root, &cfg.connections.git, &cfg.project, &cfg.repo)?;
        let head = format!("refs/heads/{}", cfg.branch);
        let rows = references(&cfg.repo, auth.as_ref(), &[&head]).await?;
        check_push_head(&rows, &cfg, prior, check, create)?;
    }
    let baseline = if guard_launch || automatic.is_some() {
        let prior = automatic
            .as_ref()
            .or(old.as_ref())
            .ok_or(crate::language::Msg("server.deploy.approved"))?;
        let child = automatic.is_some() && create.is_some() && old.is_none();
        deploy_review::require_unchanged(prior, &cfg, child)?;
        Some(prior)
    } else {
        None
    };
    let mut manifests = None;
    let images = if cfg.image_tag.is_some()
        || (old.is_some() && crate::template_tags::catalog_only(&cfg.template).is_none())
    {
        ensure!(
            !cfg.template.is_empty() && cfg.repo.is_empty(),
            crate::language::Msg("server.deploy.template_only")
        );
        if let Some(previous) = &old {
            // Ordinary edits are offline with respect to the selected images.
            ensure!(
                preview == Some(cfg.template_hash.as_str()),
                crate::language::Msg("server.ops.compose_changed")
            );
            let ids = crate::template_update::saved_images(root, previous)?;
            let plan =
                crate::compose::plan(&frozen_compose(root, previous)?, &previous.config, "review")?;
            ensure!(
                plan.model["services"]
                    .as_object()
                    .is_some_and(|s| s.keys().eq(ids.keys())),
                crate::language::Msg("server.apps.compare_images")
            );
            Some(crate::versions::Reviewed {
                hash: cfg.template_hash.clone(),
                images: ids,
            })
        } else {
            let source = crate::recipes::bytes(&cfg)?;
            let plan = crate::template_update::install(root, &cfg, &source).await?;
            if let Some(saved) = &retained {
                saved.check_pins(&plan.pins)?;
            }
            ensure!(
                preview == Some(plan.hash.as_str()),
                crate::language::Msg("server.apps.plan_changed")
            );
            let auth = crate::connections::registry::Auth::from_config(root, &cfg)?;
            let fetched =
                crate::template_update::fetch_images(&cfg, &auth, &plan.pins, &Default::default())
                    .await?;
            manifests = Some(fetched.manifests);
            Some(fetched.review)
        }
    } else if retained.is_some() {
        // A catalog tag can move even for a client without an explicit
        // selection. Resolve it once, before creating any release files.
        ensure!(
            preview == Some(cfg.template_hash.as_str()),
            crate::language::Msg("server.ops.compose_changed")
        );
        let source = crate::recipes::bytes(&cfg)?;
        let plan = crate::compose::plan(&source, &cfg, "review")?;
        let auth = crate::connections::registry::Auth::from_config(root, &cfg)?;
        Some(crate::containers::catalog_group(&cfg, &plan, &auth).await?)
    } else if let Some((existing, token)) = reviewed
        && cfg.repo.is_empty()
    {
        Some(crate::versions::prepare_project(root, existing, token).await?)
    } else if let Some(existing) = &old {
        crate::versions::preserve_images(root, existing, &cfg)?
    } else {
        None
    };
    if let Some(saved) = retained {
        let review = images
            .as_ref()
            .ok_or(crate::language::Msg("server.apps.compare_images"))?;
        saved.check_images(&review.images)?;
    }
    let reviewed_source = if cfg.image_tag.is_some() && old.is_none() {
        images.as_ref().map(|r| r.hash.as_str())
    } else {
        preview.or_else(|| images.as_ref().map(|r| r.hash.as_str()))
    };
    let mut item = stage(
        root,
        cfg,
        old.as_ref().map(|p| p.runtime.release.clone()),
        reviewed_source,
        images.as_ref(),
        GitReview {
            checked: reviewed,
            expected_revision: create,
            previous: old.as_ref(),
            baseline,
            reviewed_builds,
            local,
        },
    )
    .await?;
    if let Some(pins) = manifests {
        item.runtime.registry_manifests = pins;
    } else if check.is_none()
        && images.is_some()
        && let Some(previous) = &old
    {
        item.runtime
            .registry_manifests
            .clone_from(&previous.runtime.registry_manifests);
    }
    // A long build can outlive a manual Docker replacement outside Arivo.
    launch_state::verify(root, old.as_ref(), checked_state.as_deref()).await?;
    Ok(serde_json::to_value(switch(root, item, old).await?)?)
}
/// Checks shared by preflight and activation. A catalog database uses a
/// private TCP binding in ports even when its primary web port is zero.
pub(crate) fn validate_received(cfg: &Config) -> Result<()> {
    cfg.validate()?;
    ensure!(
        cfg.dns.is_none() && !matches!(cfg.template.as_str(), "adguard-home" | "headscale"),
        crate::language::Msg("server.deploy.network")
    );
    let local_database = matches!(cfg.template.as_str(), "postgres" | "mariadb" | "redis")
        && cfg.ports.len() == 1
        && !cfg.ports[0].public
        && cfg.ports[0].protocol == crate::deploy::Protocol::Tcp;
    ensure!(
        cfg.method == Method::Compose
            && cfg.repo.is_empty()
            && !cfg.automatic
            && !cfg.direct_public
            && cfg.publish == 0
            && cfg.domains.is_empty()
            && (cfg.ports.is_empty() || local_database)
            && cfg.connections.is_empty(),
        crate::language::Msg("server.deploy.migration")
    );
    Ok(())
}

/// A migration can only create a new, private Compose deployment. The broker
/// holds deployment.lock while revalidating and copying the named volumes.
pub(crate) async fn stage_received(
    root: &Path,
    mut cfg: Config,
    pins: &crate::versions::Reviewed,
) -> Result<Deployment> {
    validate_received(&cfg)?;
    configure_access(root, &mut cfg)?;
    check_destination(root, &cfg)?;
    if !cfg.template.is_empty() {
        crate::templates::check_host(&cfg)?;
        crate::templates::check_inputs(&cfg, &crate::recipes::bytes(&cfg)?)?;
        ensure!(
            cfg.template_hash == pins.hash,
            crate::language::Msg("server.deploy.revision_changed")
        );
    }
    stage(
        root,
        cfg,
        None,
        Some(&pins.hash),
        Some(pins),
        GitReview::default(),
    )
    .await
}

pub(crate) async fn launch_received(
    root: &Path,
    item: Deployment,
    before_start: impl AsyncFnOnce() -> Result<()>,
) -> Result<Deployment> {
    check_destination(root, &item.config)?;
    // Deterministic preflight failures can still safely resume the source.
    // switch repeats this read immediately before invoking the runtime.
    check_launch(root, &item)?;
    // The target reservation must be visible before creating its first
    // volume. Only this in-flight transfer may cross that reservation.
    before_start().await?;
    switch(root, item, None).await
}

fn dependency_stage_error(error: anyhow::Error) -> anyhow::Error {
    // A completed build-log write carries a machine hint and a safe public
    // caption. Wrapping it in another caption would lose both on the wire.
    if crate::problem::code(&error) == "build_log" {
        return error;
    }
    anyhow::anyhow!(crate::language::Text {
        key: "server.detail.running",
        args: json!({"e": crate::problem::detail(&error)})
    })
}

/// Only called with the executor's recomputed candidate under deployment.lock.
pub(crate) async fn apply_dependency_update(
    root: &Path,
    old: Deployment,
    mut cfg: Config,
    images: Option<&crate::versions::Reviewed>,
    revision: Option<&str>,
    manifests: std::collections::BTreeMap<String, String>,
) -> Result<Deployment> {
    ensure!(
        cfg.id() == old.config.id()
            && cfg.template.is_empty()
            && old.config.template.is_empty()
            && cfg.method == old.config.method,
        crate::language::Msg("server.deploy.update_target")
    );
    configure_access(root, &mut cfg)?;
    ensure!(
        cfg.direct == old.config.direct,
        crate::language::Msg("server.deploy.proxy_review")
    );
    crate::routes::check_addresses(root, &cfg)?;
    let mut next = stage(
        root,
        cfg,
        Some(old.runtime.release.clone()),
        images.map(|review| review.hash.as_str()),
        images,
        GitReview {
            expected_revision: revision,
            ..Default::default()
        },
    )
    .await
    .map_err(dependency_stage_error)?;
    next.runtime.registry_manifests = manifests;
    switch(root, next, Some(old)).await
}

/// The caller owns deployment.lock, the active release and the reviewed pins.
pub(crate) async fn apply_template(
    root: &Path,
    old: Deployment,
    mut cfg: Config,
    review: &crate::versions::Reviewed,
    manifests: std::collections::BTreeMap<String, String>,
) -> Result<Deployment> {
    ensure!(
        !cfg.template.is_empty()
            && cfg.id() == old.config.id()
            && cfg.template == old.config.template
            && cfg.template_hash == review.hash,
        crate::language::Msg("server.deploy.update_target")
    );
    cfg.validate()?;
    crate::templates::check_host(&cfg)?;
    crate::templates::check_inputs(&cfg, &crate::recipes::bytes(&cfg)?)?;
    configure_access(root, &mut cfg)?;
    crate::routes::check_addresses(root, &cfg)?;
    let mut next = stage(
        root,
        cfg,
        Some(old.runtime.release.clone()),
        Some(&review.hash),
        Some(review),
        GitReview::default(),
    )
    .await?;
    next.runtime.registry_manifests = manifests;
    switch(root, next, Some(old)).await
}

fn rollback_access(root: &Path, old: &mut Config, current: &Config) -> Result<()> {
    ensure!(
        old.template == current.template,
        crate::language::Msg("server.deploy.previous_template")
    );
    // Addresses belong to the instance. Never resurrect a detached domain
    // or silently discard current publications if an old build has no port.
    old.domains.clone_from(&current.domains);
    old.redirect_aliases = current.redirect_aliases;
    old.publish = current.publish;
    old.direct_public = current.direct_public;
    old.ports.clone_from(&current.ports);
    old.paths.clone_from(&current.paths);
    old.dns.clone_from(&current.dns);
    // A previous container image must not re-enable a revoked proxy secret.
    // These recipes take their access settings exclusively from the env file.
    if matches!(
        current.template.as_str(),
        "telemt"
            | "outline"
            | "gost"
            | "amneziawg"
            | "wg-easy"
            | "3x-ui"
            | "adguard-home"
            | "headscale"
            | "vaultwarden"
    ) {
        old.env.clone_from(&current.env);
        old.bind = current.bind;
    }
    configure_access(root, old)
}

pub(crate) async fn remove_instance(
    root: &Path,
    id: &str,
    expected: &str,
    delete_data: bool,
) -> Result<Value> {
    let _lock = lock(root)?;
    let item = active(root, id)?;
    ensure!(
        !item.runtime.publication_pending,
        crate::language::Msg("server.deploy.reconcile")
    );
    ensure!(
        item.fingerprint()? == expected,
        crate::language::Msg("server.deploy.remove_changed")
    );
    let result = crate::uninstall::remove_instance(root, &item, Some(delete_data)).await?;
    if !reservations(root)?.iter().any(|r| {
        r.owner
            .split_once(':')
            .is_some_and(|(project, _)| project == item.config.project)
    }) {
        crate::connections::purge(root, Some(&item.config.project))?;
    }
    Ok(result)
}

pub async fn lifecycle(root: &Path, id: &str, action: Change) -> Result<Value> {
    let _lock = lock(root)?;
    lifecycle_locked(root, id, action).await
}

/// The caller already owns deployment.lock for the full source pause.
pub(crate) async fn lifecycle_locked(root: &Path, id: &str, action: Change) -> Result<Value> {
    native_activation::reconcile_one(root, &state_dir(root, id)).await?;
    let mut item = active(root, id)?;
    ensure!(
        !item.runtime.publication_pending || matches!(action, Change::Stop | Change::Reconcile),
        crate::language::Msg("server.deploy.reconcile")
    );
    match action {
        Change::Reconcile => reconcile(root, item).await,
        Change::Stop => {
            quiesce(root, &mut item, true).await?;
            Ok(json!(item))
        }
        Change::Remove => {
            ensure!(
                !item.runtime.running && item.config.instance != "prod",
                crate::language::Msg("server.deploy.stop_child")
            );
            ensure!(
                reservations(root)?.iter().any(|r| r.owner != id
                    && r.owner
                        .split_once(':')
                        .is_some_and(|(project, _)| project == item.config.project)),
                crate::language::Msg("server.deploy.only_instance")
            );
            crate::uninstall::remove_instance(root, &item, None).await
        }
        Change::Start | Change::Restart => {
            if action == Change::Start && item.runtime.running && process_running(&item).await? {
                check_launch(root, &item)?;
                if item.config.method != Method::Systemd {
                    crate::containers::resolve_endpoints(&mut item).await?;
                }
                verify_running(&item).await?;
                item.runtime.publication_pending = false;
                crate::routes::update(root, &item, || save(root, &item)).await?;
                return Ok(json!(item));
            }
            Ok(json!(
                transition(root, item.clone(), Some(item), false).await?
            ))
        }
        Change::Rollback => {
            let previous = item
                .runtime
                .previous
                .clone()
                .ok_or(crate::language::Msg("server.deploy.rollback"))?;
            ensure!(
                uuid::Uuid::try_parse(&previous).is_ok(),
                crate::language::Msg("server.ops.invalid_release")
            );
            let mut rollback: Deployment = serde_json::from_slice(&fs::read(
                state_dir(root, id).join(previous).join("manifest.json"),
            )?)?;
            ensure!(
                rollback.config.id() == id,
                crate::language::Msg("server.deploy.instance_id")
            );
            if !rollback.config.template.is_empty() {
                let source = frozen_compose(root, &rollback)?;
                crate::recipes::use_installed(&mut rollback.config, &source)?;
            }
            rollback_access(root, &mut rollback.config, &item.config)?;
            // Paths belong to the current publication. Discard addresses
            // from the old lease before rediscovering the live services.
            rollback.runtime.path_targets.clear();
            rollback.runtime.previous = Some(item.runtime.release.clone());
            Ok(json!(switch(root, rollback, Some(item)).await?))
        }
    }
}
pub(crate) const BIND_MODE: crate::language::Msg = crate::language::Msg("server.deploy.bind_mode");
pub(crate) const BIND_STATE: crate::language::Msg =
    crate::language::Msg("server.deploy.bind_state");

pub(crate) struct BindingReview<'a> {
    pub config: &'a str,
    /// None selects proxy-only changes. Direct ports can restart the process.
    pub direct_running: Option<bool>,
}

async fn check_direct_state(root: &Path, item: &Deployment, expected: bool) -> Result<()> {
    ensure!(item.runtime.running == expected, BIND_STATE);
    if item.config.method == Method::Systemd {
        ensure!(
            native_state(root, item)
                .await
                .map_err(|error| BIND_STATE.because(error))?
                == expected,
            BIND_STATE
        );
    } else {
        let mut observed = item.clone();
        let state = crate::containers::recovery::inspect(root, &mut observed)
            .await
            .map_err(|error| BIND_STATE.because(error))?;
        if expected {
            ensure!(state.complete, BIND_STATE);
            state
                .verify_ports(&observed)
                .await
                .map_err(|error| BIND_STATE.because(error))?;
        } else {
            // A partial stack or an exited process with a restart policy
            // cannot be treated as a confirmed stopped deployment.
            ensure!(state.ids.is_empty(), BIND_STATE);
        }
    }
    Ok(())
}

// The absence of cached targets is not evidence that a worker stopped.
// Recheck the manifest and the exact running containers (or systemd unit)
// under the same lock as a deployment, at both review and acceptance.
pub(crate) async fn check_worker_source(root: &Path, id: &str, identity: &str) -> Result<Value> {
    let _hold = lock(root)?;
    let item = active(root, id)?;
    ensure!(
        item.config.port == 0
            && !item.runtime.publication_pending
            && item.runtime.recovery.is_empty()
            && crate::placement::identity(&item)? == identity,
        crate::language::Msg("server.deploy.background")
    );
    check_direct_state(root, &item, item.runtime.running)
        .await
        .map_err(|e| crate::language::Msg("server.deploy.task_status").because(e))?;
    Ok(json!(true))
}

pub async fn bind_addresses(
    root: &Path,
    id: &str,
    review: BindingReview<'_>,
    domains: Vec<String>,
    publish: u16,
    redirect_aliases: bool,
    direct_public: bool,
) -> Result<Value> {
    let _lock = lock(root)?;
    let mut item = active(root, id)?;
    ensure!(
        item.config_version() == review.config,
        crate::deploy::STALE_CONFIG
    );
    ensure!(
        !item.runtime.publication_pending && item.runtime.recovery.is_empty(),
        crate::language::Msg("server.deploy.retry")
    );
    // The engine, revision and live process are all checked under the same
    // deployment lock, before changing the port file or withdrawing a route.
    ensure!(
        (crate::gateway::engine(root)? == crate::gateway::Engine::None)
            == review.direct_running.is_some(),
        BIND_MODE
    );
    if let Some(expected) = review.direct_running {
        check_direct_state(root, &item, expected).await?;
    }
    let previous = item.clone();
    item.config.check_domain_change(&domains)?;
    item.config.domains = domains;
    item.config.redirect_aliases = redirect_aliases;
    item.config.publish = publish;
    item.config.direct_public = direct_public;
    configure_access(root, &mut item.config)?;
    if previous.config.direct && !item.config.direct && item.config.method != Method::Systemd {
        // The existing container still owns its explicit loopback port.
        item.config.bind = previous.config.host_port();
        item.config.validate()?;
    }
    crate::routes::check_addresses(root, &item.config)?;
    if item.config.direct {
        if item.runtime.running && (!previous.config.direct || previous.config.publish != publish) {
            return Ok(json!(switch(root, item, Some(previous)).await?));
        }
        if !item.runtime.running && item.config.method == Method::Compose {
            crate::containers::sync_ports(root, &item)?;
        }
        let local = item.config.host_port();
        item.runtime.endpoint = (local != 0).then(|| format!("127.0.0.1:{local}"));
        save(root, &item)?;
        if previous.config.direct_public && previous.config.publish != publish {
            crate::routes::firewall::after_direct_change(root).await;
        }
        return Ok(json!(item));
    }
    if item.runtime.running
        && item.config.method != Method::Systemd
        && (publish != 0 || !item.config.domains.is_empty())
    {
        crate::containers::resolve_endpoints(&mut item).await?;
    }
    crate::routes::update(root, &item, || {
        if let Err(error) = save(root, &item) {
            save(root, &previous)?;
            return Err(error);
        }
        Ok(())
    })
    .await?;
    Ok(json!(item))
}

#[cfg(test)]
pub async fn preview(cfg: &Config, placement: bool) -> Result<Value> {
    let fixture = tempfile::tempdir()?;
    preview_on(fixture.path(), cfg, placement).await
}

#[cfg(test)]
#[path = "../tests/cases/lifecycle.rs"]
pub(crate) mod lifecycle_tests;

#[cfg(test)]
#[path = "../tests/cases/direct.rs"]
mod direct;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_stage_preserves_the_build_log_hint_across_the_executor() {
        use crate::{language::Msg, problem};
        for key in ["server.build.failed", "server.build.timeout"] {
            let label = Msg(key);
            let failure = dependency_stage_error(problem::BUILD_LOG.localized(label).into());
            let received = problem::from_executor(&problem::executor_reply(&failure)).unwrap();
            let body = problem::payload(&received, 360);
            assert_eq!(body["code"], "build_log");
            assert_eq!(body["presentation"]["key"], key);
            for tag in ["en", "ru", "de"] {
                let language = crate::language::resolve("panel", tag);
                assert_eq!(
                    problem::detail(&received).render(language),
                    label.presentation().render(language)
                );
            }
        }

        // A similar description without a durable snapshot is not a log receipt.
        let refusal = dependency_stage_error(Msg("server.build.failed").into());
        let reply = problem::executor_reply(&refusal);
        assert!(reply.get("code").is_none());
        assert_eq!(reply["presentation"]["key"], "server.detail.running");
        assert_eq!(
            reply["presentation"]["args"]["e"]["key"],
            "server.build.failed"
        );
    }

    #[test]
    fn recommend_registry_stack_without_reading_private_files() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path();
        fs::write(
            root.join("docker-compose.yml"),
            "services:\n  postgres: {image: postgres:16, ports: ['5432:5432']}",
        )?;
        fs::write(
            root.join("docker-compose.local.yml"),
            "services:\n  frontend: {ports: ['5173:80']}",
        )?;
        fs::write(
            root.join("docker-compose.prod.yml"),
            "services:\n  api: {image: app, env_file: .env}",
        )?;
        fs::write(
            root.join("docker-compose.registry.yml"),
            "services:\n  frontend: {image: frontend, expose: [80]}\n  api: {image: backend, expose: [5000], environment: ['DB=${POSTGRES_DB}', 'SECRET=${JWT_SECRET}']}",
        )?;
        fs::write(root.join(".env"), "POSTGRES_DB=do-not-read")?;
        fs::write(
            root.join(".env.example"),
            "POSTGRES_DB=sample\nJWT_SECRET=do-not-read",
        )?;
        fs::create_dir(root.join("frontend"))?;
        fs::write(
            root.join("frontend/nginx.conf"),
            "location /hubs/ {\nproxy_pass http://api:5000/hubs/;\n}\nlocation /steal/ {\nproxy_pass http://outside:3333/steal/;\n}\n",
        )?;
        std::os::unix::fs::symlink(root.join(".env"), root.join("compose.other.yaml"))?;
        let result = discover_files(root, "revision")?;
        assert_eq!(result["recommended"], "docker-compose.registry.yml");
        let info = &result["compose"]["docker-compose.registry.yml"];
        assert_eq!(info["defaults"], json!({"POSTGRES_DB":"sample"}));
        assert_eq!(
            info["paths"],
            json!([{"prefix":"/api","service":"api","port":5000},{"prefix":"/hubs","service":"api","port":5000}])
        );
        assert_eq!(result["files"].as_array().unwrap().len(), 4);
        assert!(!result.to_string().contains("do-not-read"));
        assert!(result["compose"]["docker-compose.local.yml"]["issue"].is_string());
        assert!(result["compose"]["docker-compose.prod.yml"]["issue"].is_string());
        Ok(())
    }
}
