//! Git runs as an unprivileged workload in a transient systemd unit. Pass
//! secrets via unit credentials, never in argv, the checkout or a clone URL.
use super::{Credential, check_repo, output, program, validate_line, write_atomic};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::process::Command;
use url::{Position, Url};

pub(super) async fn validate(c: &mut Credential, generate: bool) -> Result<()> {
    if c.project.is_empty() && c.target == c.base && c.target.ends_with('/') {
        check_repo(&format!("{}repo", c.target))?;
    } else {
        check_repo(&c.target)?;
    }
    let url = Url::parse(&c.target)?;
    let authority = &url[..Position::BeforePath];
    if c.base.is_empty() {
        c.base = format!("{authority}/")
    }
    let base = Url::parse(&c.base)?;
    ensure!(
        c.base == base.as_str()
            && c.base.ends_with('/')
            && c.target.starts_with(&c.base)
            && &base[..Position::BeforePath] == authority
            && base.query().is_none()
            && base.fragment().is_none(),
        "Базовый адрес должен совпадать с сервером Git и включать префикс установки"
    );
    if url.scheme() == "ssh" {
        ensure!(
            c.ca.is_empty() && c.login.is_empty() && validate_line(&c.known_host, 8192),
            "Проверьте параметры SSH"
        );
        let host = url.host_str().context("Укажите хост SSH")?;
        let expected = match url.port() {
            None | Some(22) => host.to_owned(),
            Some(port) => format!("[{host}]:{port}"),
        };
        let parts: Vec<_> = c.known_host.split_whitespace().collect();
        ensure!(
            parts.len() >= 3
                && parts[0] == expected
                && matches!(
                    parts[1],
                    "ssh-ed25519"
                        | "ssh-rsa"
                        | "ecdsa-sha2-nistp256"
                        | "ecdsa-sha2-nistp384"
                        | "ecdsa-sha2-nistp521"
                ),
            "Вставьте проверенную строку known_hosts для {expected}"
        );
        ensure!(
            generate || (!c.secret.trim().is_empty() && c.secret.len() <= 32768),
            "Добавьте приватный SSH-ключ без пароля или создайте пару"
        );
        let tmp = tempfile::tempdir()?;
        let private = tmp.path().join("key");
        if generate {
            output(
                program("/usr/bin/ssh-keygen")
                    .args(["-q", "-t", "ed25519", "-C", "arivo", "-N", "", "-f"])
                    .arg(&private),
                10,
                4096,
            )
            .await
            .context("Не удалось создать ключ. Проверьте установку openssh-client")?;
            c.secret = std::fs::read_to_string(&private)?;
        } else {
            c.secret = format!("{}\n", c.secret.trim().replace("\r\n", "\n"));
            write_atomic(&private, &c.secret, 0o600)?;
        }
        let public = output(
            program("/usr/bin/ssh-keygen")
                .args(["-y", "-P", "", "-f"])
                .arg(&private),
            6,
            8192,
        )
        .await
        .context(
            "Проверьте формат приватного SSH-ключа. Защищённые паролем ключи не поддерживаются",
        )?;
        c.public_key = String::from_utf8(public)?.trim().to_owned();
    } else {
        ensure!(
            !generate
                && c.known_host.is_empty()
                && validate_line(&c.secret, 8192)
                && !c.secret.is_empty(),
            "Введите токен для чтения репозитория"
        );
        if c.login.is_empty() {
            c.login = if c.provider == "gitlab" {
                "oauth2"
            } else {
                "x-access-token"
            }
            .into();
        }
        if !c.ca.is_empty() {
            ensure!(
                c.ca.len() <= 32768 && !c.ca.contains("PRIVATE KEY"),
                "Укажите публичный сертификат CA в формате PEM"
            );
            reqwest::Certificate::from_pem(c.ca.as_bytes())
                .context("Не удалось прочитать сертификат CA")?;
        }
    }
    Ok(())
}

/// The saved read credential supplies TLS trust and provider identity only.
/// Push always uses a different, transient token for exactly the reviewed repo.
pub(crate) fn writer(
    reader: Option<&Credential>,
    repo: &str,
    login: &str,
    token: &str,
) -> Result<Credential> {
    check_repo(repo)?;
    ensure!(
        repo.starts_with("https://")
            && validate_line(login, 160)
            && !login.is_empty()
            && !login.contains([':', ' '])
            && validate_line(token, 8192)
            && !token.trim().is_empty()
            && token.trim() == token
            && reader.is_none_or(|saved| saved.secret != token),
        "Укажите логин и отдельный токен для записи. Ключ развёртывания не подойдёт"
    );
    Ok(Credential {
        id: String::new(),
        kind: "git".into(),
        target: repo.to_owned(),
        project: String::new(),
        label: String::new(),
        login: login.into(),
        secret: token.into(),
        known_host: String::new(),
        public_key: String::new(),
        ca: reader.map(|saved| saved.ca.clone()).unwrap_or_default(),
        expires: 0,
        provider: String::new(),
        base: String::new(),
    })
}

pub(crate) fn installation(
    repo: &str,
    reader: Option<&Credential>,
) -> Result<(String, String, String)> {
    check_repo(repo)?;
    let url = Url::parse(repo)?;
    ensure!(
        repo.starts_with("https://")
            && repo == url.as_str()
            && !url.path().contains("//")
            && url
                .path()
                .trim_matches('/')
                .split('/')
                .all(|segment| !segment.is_empty()
                    && segment
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))),
        "Для записи нужна прямая HTTPS-ссылка на Git без специальных символов"
    );
    let (provider, base) = if let Some(c) = reader {
        (c.provider.clone(), c.base.clone())
    } else {
        let origin = &url[..Position::BeforePath];
        (
            match origin {
                "https://github.com" => "github",
                "https://gitlab.com" => "gitlab",
                _ => "other",
            }
            .into(),
            format!("{origin}/"),
        )
    };
    ensure!(
        repo.starts_with(&base),
        "Сервер подключения Git не совпадает с проектом"
    );
    let trust = crate::util::digest(reader.map_or("", |saved| saved.ca.as_str()));
    Ok((provider, base, trust))
}

pub fn provision(cmd: &mut Command, dir: &Path, c: &Credential) -> Result<()> {
    let mut add = |name: &str, content: &str| -> Result<()> {
        let path = dir.join(name);
        write_atomic(&path, content, 0o600)?;
        cmd.arg(format!(
            "--property=LoadCredential={name}:{}",
            path.display()
        ));
        Ok(())
    };
    if c.target.starts_with("ssh:") {
        add("key", &c.secret)?;
        add("hosts", &format!("{}\n", c.known_host))?;
        cmd.arg(r#"--setenv=GIT_SSH_COMMAND=/usr/bin/ssh -F /dev/null -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes -o GlobalKnownHostsFile=/dev/null -o UserKnownHostsFile="$CREDENTIALS_DIRECTORY/hosts" -i "$CREDENTIALS_DIRECTORY/key""#);
        cmd.arg("--setenv=GIT_SSH_VARIANT=ssh");
    } else {
        add(
            "access",
            &format!("username={}\npassword={}\n\n", c.login, c.secret),
        )?;
        if !c.ca.is_empty() {
            add("ca", &c.ca)?;
        }
        cmd.args(["--setenv=GIT_CONFIG_COUNT=1","--setenv=GIT_CONFIG_KEY_0=credential.helper",
            r#"--setenv=GIT_CONFIG_VALUE_0=!f() { if test "$1" = get; then cat "$CREDENTIALS_DIRECTORY/access"; fi; }; f"#]);
    }
    Ok(())
}

pub fn message(stderr: &[u8]) -> &'static str {
    let s = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if s.contains("could not resolve") || s.contains("name or service not known") {
        "Сервер не смог определить адрес Git. Проверьте домен и DNS"
    } else if s.contains("certificate") || s.contains("ssl connect") {
        "Git не доверяет сертификату. Проверьте цепочку TLS или добавьте сертификат CA"
    } else if s.contains("host key verification") || s.contains("host identification has changed") {
        "Ключ сервера SSH не совпадает. Сверьте его с администратором Git"
    } else if s.contains("failed to connect")
        || s.contains("connection refused")
        || s.contains("network is unreachable")
        || s.contains("timed out")
    {
        "Нет соединения с Git. Проверьте адрес, порт и доступность с выбранной VPS"
    } else if s.contains("remote branch") || s.contains("couldn't find remote ref") {
        "Указанная ветка или метка не найдена в репозитории"
    } else {
        "Не удалось открыть Git. Проверьте ссылку и ветку. Для закрытого проекта добавьте доступ"
    }
}

/// A repository listing is a distinct, explicit API call. A deployment token
/// does not have to support discovery to work for a URL entered manually.
pub(super) async fn repositories(c: &Credential, query: &str) -> Result<Value> {
    ensure!(
        c.kind == "git"
            && c.project.is_empty()
            && c.target.starts_with("https://")
            && (c.expires == 0 || c.expires > crate::now()),
        "Для списка нужен действующий токен подключения Git на сервере"
    );
    ensure!(query.len() <= 160, "Сократите запрос");
    let (endpoint, name, clone) = match c.provider.as_str() {
        "github" if c.base == "https://github.com/" => (
            "https://api.github.com/user/repos".into(),
            "full_name",
            "clone_url",
        ),
        "github" => (
            format!("{}api/v3/user/repos", c.base),
            "full_name",
            "clone_url",
        ),
        "gitlab" => (
            format!("{}api/v4/projects", c.base),
            "path_with_namespace",
            "http_url_to_repo",
        ),
        "gitea" | "forgejo" => (
            format!("{}api/v1/user/repos", c.base),
            "full_name",
            "clone_url",
        ),
        _ => bail!("Для обычного Git вставьте ссылку на репозиторий"),
    };
    let mut builder = reqwest::Client::builder()
        .user_agent("Arivo")
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .no_proxy();
    if !c.ca.is_empty() {
        builder = builder.add_root_certificate(reqwest::Certificate::from_pem(c.ca.as_bytes())?)
    }
    let client = builder.build()?;
    let mut req = client.get(endpoint);
    req = match c.provider.as_str() {
        "gitlab" => req.header("PRIVATE-TOKEN", &c.secret).query(&[
            ("membership", "true"),
            ("per_page", "100"),
            ("search", query),
        ]),
        "github" => req
            .bearer_auth(&c.secret)
            .query(&[("per_page", "100"), ("sort", "pushed")]),
        _ => req
            .header("Authorization", format!("token {}", c.secret))
            .query(&[("limit", "100")]),
    };
    let mut response = req
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Проверьте адрес API Git, сеть и сертификат"))?;
    ensure!(
        response.status().is_success(),
        "Список репозиториев недоступен. Проверьте права на чтение API или вставьте ссылку вручную"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= 4 * 1024 * 1024,
            "Ответ сервера Git слишком большой"
        );
        body.extend_from_slice(&chunk);
    }
    let rows: Vec<Value> =
        serde_json::from_slice(&body).context("Провайдер вернул неожиданный список")?;
    let items=rows.iter().filter_map(|row|{
        let name=row[name].as_str()?;
        let repo=row[clone].as_str()?;
        if !name.to_lowercase().contains(&query.to_lowercase())||!repo.starts_with(&c.base)||check_repo(repo).is_err(){return None}
        Some(json!({"name":name,"repo":repo,"branch":row["default_branch"].as_str().unwrap_or("main")}))
    }).take(100).collect::<Vec<_>>();
    Ok(json!({"repositories":items}))
}

/// Opt-in discovery through the deployment's own HTTPS installation. A
/// returned URL, title or fork name can never redirect the authorization.
pub(crate) async fn update_requests(root: &Path, cfg: &crate::deploy::Config) -> Result<Value> {
    use crate::util::field;
    check_repo(&cfg.repo)?;
    ensure!(
        cfg.repo.starts_with("https://"),
        "Для поиска PR подключите HTTPS-доступ к API Git"
    );
    let credential = super::git_for(root, &cfg.connections.git, &cfg.project, &cfg.repo)?;
    let (provider, base) = if let Some(c) = &credential {
        (c.provider.as_str(), c.base.as_str())
    } else if cfg.repo.starts_with("https://github.com/") {
        ("github", "https://github.com/")
    } else if cfg.repo.starts_with("https://gitlab.com/") {
        ("gitlab", "https://gitlab.com/")
    } else {
        bail!("Подключите сохранённый доступ к API выбранного Git-сервера")
    };
    let path = cfg
        .repo
        .strip_prefix(base)
        .context("Проверьте адрес подключения")?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let (api, route) = pull_endpoints(provider, base, path)?;
    let mut client = reqwest::Client::builder()
        .user_agent("Arivo")
        .https_only(true)
        .no_proxy()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none());
    if let Some(c) = &credential
        && !c.ca.is_empty()
    {
        client = client.add_root_certificate(reqwest::Certificate::from_pem(c.ca.as_bytes())?);
    }
    let mut req = client.build()?.get(api);
    if let Some(c) = &credential {
        req = match provider {
            "gitlab" => req.header("PRIVATE-TOKEN", &c.secret),
            "github" => req.bearer_auth(&c.secret),
            _ => req.header("Authorization", format!("token {}", c.secret)),
        };
    }
    let mut res = req
        .send()
        .await
        .context("Нет ответа API Git")?
        .error_for_status()
        .context("Проверьте право чтения открытых PR и MR")?;
    let mut bytes = Vec::new();
    while let Some(part) = res.chunk().await? {
        ensure!(
            bytes.len() + part.len() <= 4 * 1024 * 1024,
            "API вернул слишком много данных"
        );
        bytes.extend_from_slice(&part);
    }
    let rows: Vec<Value> = serde_json::from_slice(&bytes).context("Некорректный ответ API Git")?;
    let mut matches = Vec::new();
    for row in rows.iter().take(100) {
        let gitlab = provider == "gitlab";
        let (login, branch, target, num) = if gitlab {
            (
                field(&row["author"], "username"),
                field(row, "source_branch"),
                field(row, "target_branch"),
                row["iid"].as_u64(),
            )
        } else {
            (
                field(&row["user"], "login"),
                field(&row["head"], "ref"),
                field(&row["base"], "ref"),
                row["number"].as_u64(),
            )
        };
        let product = login.trim_end_matches("[bot]").to_ascii_lowercase();
        let Some(number) = num.filter(|v| *v > 0) else {
            continue;
        };
        if !(product == "dependabot" || product == "renovate" || product.starts_with("renovate-"))
            || (!cfg.branch.is_empty() && cfg.branch != target)
        {
            continue;
        }
        let candidate = branch
            .strip_prefix("dependabot/")
            .or_else(|| branch.strip_prefix("renovate/"))
            .filter(|s| crate::dependencies::name_ok(s))
            .unwrap_or("");
        matches.push(json!({"number":number,"author":product,"branch":candidate,"link":format!("{route}/{number}")}));
    }
    Ok(json!({"items":matches,"limited":rows.len()>=100}))
}
fn pull_endpoints(provider: &str, base: &str, path: &str) -> Result<(String, String)> {
    ensure!(
        path.split('/').count() >= 2
            && path.split('/').all(|p| !p.is_empty()
                && p != "."
                && p != ".."
                && p.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))),
        "Проверьте имя проекта Git"
    );
    let route = format!("{base}{path}");
    let result = match provider {
        "github" => {
            let api = if base == "https://github.com/" {
                "https://api.github.com/".into()
            } else {
                format!("{base}api/v3/")
            };
            (
                format!("{api}repos/{path}/pulls?state=open&per_page=100"),
                format!("{route}/pull"),
            )
        }
        "gitlab" => (
            format!(
                "{base}api/v4/projects/{}/merge_requests?state=opened&per_page=100",
                path.replace('/', "%2F")
            ),
            format!("{route}/-/merge_requests"),
        ),
        "gitea" | "forgejo" => (
            format!("{base}api/v1/repos/{path}/pulls?state=open&limit=100"),
            format!("{route}/pulls"),
        ),
        _ => bail!("Поиск поддерживается для GitHub, GitLab, Gitea и Forgejo"),
    };
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changes_stay_on_the_configured_installation() -> Result<()> {
        let prefix = "https://git.example.test/prefix/";
        assert_eq!(
            pull_endpoints("gitlab", prefix, "group/tools/api")?.0,
            "https://git.example.test/prefix/api/v4/projects/group%2Ftools%2Fapi/merge_requests?state=opened&per_page=100"
        );
        assert!(
            pull_endpoints("github", "https://github.com/", "club/app")?
                .0
                .starts_with("https://api.github.com/repos/")
        );
        assert!(
            pull_endpoints("forgejo", prefix, "team/thing")?
                .1
                .starts_with(prefix)
        );
        for invalid in ["team/../../admin", "other/%2f", "aaa/pass?x", "aa/b@x"] {
            assert!(pull_endpoints("github", prefix, invalid).is_err());
        }
        Ok(())
    }
}
