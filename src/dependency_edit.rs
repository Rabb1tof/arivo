//! Prepare a narrowly scoped change against the installed Git commit. The
//! browser and delegated clients can name packages, never paths or file bodies.
//! Rebuild the same diff from a fresh bare fetch before creating a single ref.
use crate::{
    broker::Task,
    connections,
    deploy::{Deployment, branch},
    node::Node,
    runtime,
    util::{digest, field, safe_file},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

#[path = "dependency_files.rs"]
mod files;
#[path = "dependency_git.rs"]
mod git;
pub(crate) use files::{archive, supported};

const PYTHON: &str = "requirements.txt";
const LOCK: &str = "package-lock.json";
const MANIFEST: &str = "package.json";
const PREFIX: &str = "arivo-deps-";
const MAX_CHANGES: usize = 8;
const MAX_FILE: usize = 2 * 1024 * 1024;

pub(crate) fn reserved(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|id| id.len() == 20 && id.bytes().all(|c| c.is_ascii_hexdigit()))
}

#[derive(Deserialize, Serialize, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Change {
    source: String,
    name: String,
    version: String,
    target: String,
}

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Approval {
    repo: String,
    branch: String,
    files: Vec<String>,
    plan: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    login: String,
    token: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(default, rename = "request_id")]
    _request_id: Option<uuid::Uuid>,
    id: String,
    release: String,
    artifact: String,
    base: String,
    changes: Vec<Change>,
    #[serde(default)]
    public_npm: bool,
    #[serde(default)]
    approval: Option<Approval>,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    write: Option<Access>,
}

impl Request {
    fn parse(data: Value, publish: bool, delegated: bool) -> Result<Self> {
        let mut r: Self = serde_json::from_value(data)
            .map_err(|_| anyhow::anyhow!("Проверьте параметры обновления зависимостей"))?;
        ensure!(
            branch(&r.base)
                && !reserved(&r.base)
                && matches!(r.artifact.len(), 40 | 64)
                && r.artifact.bytes().all(|c| c.is_ascii_hexdigit()),
            "Укажите исходную ветку с коммитом установленной сборки"
        );
        ensure!(
            !r.changes.is_empty() && r.changes.len() <= MAX_CHANGES,
            "Выберите от одной до восьми зависимостей"
        );
        ensure!(
            publish == r.confirm
                && publish == r.approval.is_some()
                && r.write.is_some() == (publish && !delegated),
            "Сначала проверьте файлы и подтвердите создание ветки. Отдельный токен вводит владелец"
        );
        r.changes.sort();
        for change in &r.changes {
            files::validate(change)?;
        }
        ensure!(
            !r.changes
                .windows(2)
                .any(|w| w[0].source == w[1].source && w[0].name == w[1].name),
            "Выберите каждую зависимость один раз"
        );
        ensure!(
            r.public_npm || r.changes.iter().all(|c| c.source != LOCK),
            "Разрешите проверку выбранных npm-пакетов через registry.npmjs.org"
        );
        Ok(r)
    }

    fn check(&self, item: &Deployment) -> Result<()> {
        ensure!(
            item.config.id() == self.id
                && item.runtime.release == self.release
                && item.runtime.revision == self.artifact
                && !item.config.repo.is_empty()
                && item.config.template.is_empty(),
            "Установка изменилась или собрана без Git. Откройте зависимости актуальной сборки"
        );
        ensure!(
            item.config.branch == self.base
                || item.config.branch.eq_ignore_ascii_case(&self.artifact),
            "Исходная ветка должна совпадать с веткой приложения"
        );
        if !item.config.directory.is_empty() {
            safe_file(&item.config.directory)?;
        }
        Ok(())
    }

    fn check_snapshot(&self, root: &Path, item: &Deployment) -> Result<()> {
        let capture = runtime::control_dir(root, item).join("components.json");
        let value: Value = serde_json::from_slice(
            &runtime::read_limited(&capture, 540 * 1024)
                .context("Нет снимка состава сборки. Обновите приложение из Git")?,
        )?;
        ensure!(
            value["revision"] == self.artifact
                && self.changes.iter().all(|change| {
                    value["report"]["components"]
                        .as_array()
                        .is_some_and(|components| {
                            components.iter().any(|c| {
                                c["source"] == change.source
                                    && c["name"] == change.name
                                    && c["version"] == change.version
                                    && c["ecosystem"]
                                        == if change.source == LOCK { "npm" } else { "pypi" }
                            })
                        })
                }),
            "Выберите точные версии из lock-файла или requirements.txt этой сборки. Отчёт CI доступен для чтения"
        );
        Ok(())
    }
}

struct Patch {
    path: String,
    content: String,
    diff: Vec<Value>,
}

/// The controller holds no raw source. For delegated writes obtain a fresh
/// node-produced diff for the owner instead of echoing caller-supplied fields.
pub(crate) fn review_query(data: &Value) -> Result<Value> {
    let r = Request::parse(data.clone(), true, true)?;
    Ok(
        json!({"id":r.id,"base":r.base,"artifact":r.artifact,"release":r.release,
        "public_npm":r.public_npm,"changes":r.changes}),
    )
}

pub(crate) fn owner_grant(data: &Value) -> Result<Value> {
    let access: Access = serde_json::from_value(data["write"].clone())
        .map_err(|_| anyhow::anyhow!("Введите отдельный токен для создания ветки"))?;
    ensure!(
        !access.login.is_empty() && !access.token.trim().is_empty() && data["confirm"] == true,
        "Подтвердите файлы, ветку и запись отдельным токеном"
    );
    Ok(json!({"login":access.login,"token":access.token}))
}

pub(crate) async fn call(node: &Node, publish: bool, data: Value) -> Result<Value> {
    let request = Request::parse(data.clone(), publish, false)?;
    let _hold = if publish {
        Some(node.write_slot().await?)
    } else {
        None
    };
    request.check(&node.deployment(&request.id).await?)?;
    let result = node
        .broker
        .run(Task::DependencyEdit { publish, data })
        .await?;
    if publish {
        node.db
            .record(
                "dependencies",
                Some((&request.id, "user", "done")),
                format!(
                    "Зависимости · {} · {} · {}",
                    request.id,
                    field(&result, "branch"),
                    field(&result, "commit")
                ),
            )
            .await?;
    }
    Ok(result)
}

pub(crate) async fn executor(root: &Path, publish: bool, data: Value) -> Result<Value> {
    let request = Request::parse(data, publish, false)?;
    let _hold = if publish {
        Some(runtime::lock(root)?)
    } else {
        None
    };
    let item = runtime::active(root, &request.id)?;
    request.check(&item)?;
    request.check_snapshot(root, &item)?;
    let cfg = &item.config;
    let read = connections::git_for(root, &cfg.connections.git, &cfg.project, &cfg.repo)?;
    let (provider, installation, trust) = connections::git::installation(&cfg.repo, read.as_ref())?;
    let source = git::Repository::open(root, &cfg.repo, read.as_ref(), &request).await?;
    let patches = files::prepare(&source, &cfg.directory, &request.changes).await?;
    let files = patches.iter().map(|p| p.path.clone()).collect::<Vec<_>>();
    let hashes = patches
        .iter()
        .map(|p| digest(&p.content))
        .collect::<Vec<_>>();
    // Bind review to the repo, source commit, destination, every modified
    // byte, and the specific installation and saved read grant.
    let content = digest(serde_json::to_vec(&(
        &cfg.repo,
        &request.artifact,
        &files,
        &hashes,
    ))?);
    let branch = format!("{PREFIX}{}", &content[..20]);
    let plan = digest(serde_json::to_vec(&(
        &request.id,
        &request.release,
        &request.base,
        &branch,
        &cfg.connections.git,
        &provider,
        &installation,
        &trust,
        &request.changes,
        &content,
    ))?);
    let approval = Approval {
        repo: connections::git::branch_url(&cfg.repo)?,
        branch,
        files,
        plan,
    };
    if !publish {
        source.available(&request, &approval.branch).await?;
        let diff = patches
            .iter()
            .map(|p| json!({"path":p.path,"lines":p.diff}))
            .collect::<Vec<_>>();
        let link = git::compare(&approval, &provider, &request.base);
        return Ok(
            json!({"id":request.id,"release":request.release,"artifact":request.artifact,
            "base":request.base,"approval":approval,"diff":diff,"provider":provider,
            "installation":installation,"compare":link}),
        );
    }
    ensure!(
        request.approval.as_ref() == Some(&approval),
        "Изменились репозиторий, исходники или план. Проверьте изменения заново"
    );
    let access = request.write.as_ref().context("Введите токен для записи")?;
    let writer =
        connections::git::writer(read.as_ref(), &approval.repo, &access.login, &access.token)?;
    let commit = source.commit(&request, &patches).await?;
    source.publish(&request, &approval, &writer, &commit).await
}

#[cfg(test)]
#[path = "../tests/cases/dependency_edit.rs"]
mod tests;
