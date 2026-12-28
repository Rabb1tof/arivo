//! Root-side, tentative OpenSSH policy changes. Configuration and PAM
//! recovery remain independent of the panel and of all SSH connections.
use crate::{
    runtime,
    util::{digest, text, write_atomic},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[path = "ssh_config_policy.rs"]
mod policy;
use policy::{Account, Binding, Effective, Factor, Overlay};
pub(crate) use policy::{guard_group_reuse, guard_linux};
#[path = "ssh_config_host.rs"]
mod host;
#[path = "ssh_config_mfa.rs"]
mod mfa;
#[path = "ssh_config_recovery.rs"]
mod recovery;
#[cfg(test)]
#[path = "ssh_config/tests.rs"]
mod tests;
#[cfg(test)]
tokio::task_local! { static TEST_HOST:std::sync::Arc<tests::Fake>; }

const PENDING: &str = "pending-ssh-config";
const PLAN_LIFE: i64 = 600;
const WINDOW: i64 = 180;
const DRIFT: &str = "Условия SSH изменились или срок плана истёк. Проверьте настройки заново";

pub(crate) fn guard(root: &Path) -> Result<()> {
    ensure!(
        !root.join(PENDING).try_exists()?,
        "Сначала подтвердите или отмените изменение SSH"
    );
    Ok(())
}

pub async fn recover(root: &Path, ticket: Option<&str>, boot: bool) -> Result<()> {
    ensure!(
        cfg!(test) || crate::install::root(),
        "Восстановление SSH доступно только администратору сервера"
    );
    let _hold = runtime::lock_raw(root)?;
    recovery::expire(root, ticket, boot).await
}

struct Snapshot {
    main: host::Document,
    base: String,
    overlay: Overlay,
    effective: Effective,
    users: Vec<Account>,
    groups: BTreeSet<String>,
    service: host::Service,
    sessions: Vec<host::Session>,
    history: Vec<host::Login>,
    pam: mfa::Pam,
    security_keys: bool,
    stamp: String,
}

impl Snapshot {
    fn account(&self, name: &str) -> Result<&Account> {
        self.users
            .iter()
            .find(|u| u.name == name)
            .context("Не найден локальный пользователь Linux с оболочкой")
    }

    fn session(&self, user: &Account) -> Result<&host::Session> {
        host::verified(user, &self.sessions, &self.history, 0, &BTreeSet::new())
            .map(|r| r.0)
            .context("Оставьте открытым SSH-подключение по постоянному ключу и повторите проверку")
    }

    fn has_admin(&self) -> bool {
        self.users
            .iter()
            .any(|u| u.admin && u.key && u.verified && u.allowed && u.mfa.is_none())
    }

    // A brand new machine may have a single permanent root key. It is
    // acceptable evidence for appending the separate source once, never for
    // replacing any authentication policy or changing root's own access.
    fn prepare_root(&self) -> bool {
        !self.has_admin()
            && !self.effective.settings.managed_keys
            && matches!(
                self.effective.settings.root.as_str(),
                "yes" | "prohibit-password"
            )
            && self.users.iter().any(|u| {
                u.uid == 0
                    && u.name == "root"
                    && u.home == Path::new("/root")
                    && u.allowed
                    && u.key
                    && u.verified
                    && u.mfa.is_none()
            })
    }

    fn public(&self) -> Value {
        let eligible = self.has_admin();
        let prepare_root = self.prepare_root();
        let reason = if eligible {
            ""
        } else if prepare_root {
            "Подтверждён постоянный вход root. Сейчас можно только подключить ключи Arivo. Для других настроек нужен обычный администратор sudo."
        } else {
            "Войдите по постоянному ключу обычного администратора sudo и оставьте сеанс открытым. Затем обновите проверку."
        };
        let mut diagnostics = vec![
            "Служба ssh.service запущена. Конфигурация проверена через sshd -t и sshd -T."
                .to_owned(),
        ];
        if !self.service.port_reason.is_empty() {
            diagnostics.push(self.service.port_reason.clone());
        }
        if !self.effective.settings.managed_keys {
            diagnostics.push("Основные файлы SSH остаются на месте. Для выдачи ключей Arivo можно подключить отдельный источник.".into())
            ;
            if !eligible
                && !prepare_root
                && matches!(
                    self.effective.settings.root.as_str(),
                    "yes" | "prohibit-password"
                )
            {
                diagnostics.push("Если на новом сервере есть только root, для подготовки источника подходит открытый сеанс root по уже установленному постоянному ключу. Парольного входа недостаточно.".into())
            }
        }
        json!({"available":true,"editable":eligible,"prepare_root":prepare_root,"reason":reason,"diagnostics":diagnostics,
            "settings":self.effective.settings,"users":self.users,"groups":self.groups,
            "socket":self.service.socket,"port_editable":self.service.port_reason.is_empty(),"port_reason":self.service.port_reason,
            "totp_available":self.pam.reason.is_empty(),"totp_reason":self.pam.reason,
            "mfa_setup":mfa::setup()})
    }
}

fn bind_factors(users: &mut [Account], overlay: &Overlay) -> Result<()> {
    for user in users.iter_mut() {
        user.mfa = None;
    }
    for (name, binding) in &overlay.factors {
        let user = users
            .iter_mut()
            .find(|u| u.name == *name && u.uid == binding.uid && u.uid != 0)
            .context(
                "Изменилась учётная запись с настроенным вторым фактором. Проверьте её на сервере",
            )?;
        user.mfa = Some(binding.method);
    }
    Ok(())
}

async fn validate_effective(
    file: &Path,
    desired: &Effective,
    users: &[Account],
    all: bool,
) -> Result<()> {
    let mut defaults = desired.settings.clone();
    defaults.password_users.clear();
    let effective = policy::effective(&host::options(file, None, 0).await?, None)?;
    ensure!(
        effective.settings == defaults && effective.paths == desired.paths,
        "OpenSSH не подтвердил общие параметры входа"
    );
    // All Match blocks outside our markers are rejected. For the live view
    // verify every exception, root and each possible recovery administrator.
    for u in users.iter().filter(|u| {
        all || u.uid == 0
            || u.admin
            || u.mfa.is_some()
            || desired.settings.password_users.contains_key(&u.name)
    }) {
        let actual =
            policy::effective(&host::options(file, Some(u), defaults.port).await?, Some(u))?;
        let mut expected = defaults.clone();
        expected.password = u.mfa.is_none()
            && desired
                .settings
                .password_users
                .get(&u.name)
                .copied()
                .unwrap_or(defaults.password);
        ensure!(
            actual.settings == expected && actual.paths == desired.paths,
            "OpenSSH не подтвердил параметры пользователя {}",
            u.name
        );
    }
    Ok(())
}

async fn inspect(root: &Path, details: bool) -> Result<Snapshot> {
    inspect_with(root, details, None).await
}

async fn inspect_with(
    root: &Path,
    details: bool,
    observed: Option<&mut Value>,
) -> Result<Snapshot> {
    host::check_host().await?;
    let file = host::path(host::MAIN);
    let main = host::read(&file)?;
    let (overlay, body) = Overlay::extract(&main.text)?;
    let base = body.to_owned();
    let (includes, pinned, restriction) = host::includes(&base, None)?;
    host::syntax(&file).await?;
    let global = host::options(&file, None, 0).await?;
    if let Some(view) = observed {
        *view = policy::observed(&global);
    }
    if let Some(reason) = restriction {
        bail!(reason);
    }
    let mut service = host::service().await?;
    if pinned && service.port_reason.is_empty() {
        service.port_reason =
            "Port или ListenAddress заданы вручную. Проверьте их на сервере перед сменой порта."
                .into();
    }
    let mut effective = policy::effective(&global, None)?;
    effective.settings.password_users = overlay.overrides();
    ensure!(
        !effective.settings.key_only
            || (overlay.factors.is_empty() && effective.settings.password_users.is_empty()),
        "Общее требование ключа пересекается с индивидуальными условиями входа. Проверьте AuthenticationMethods и Match на сервере"
    );
    host::listeners(&service, effective.settings.port, None).await?;
    let passwd = runtime::read_limited(&host::path("/etc/passwd"), 1024 * 1024)?;
    let group = runtime::read_limited(&host::path("/etc/group"), 1024 * 1024)?;
    let (mut users, groups) =
        policy::accounts(std::str::from_utf8(&passwd)?, std::str::from_utf8(&group)?)?;
    bind_factors(&mut users, &overlay)?;
    effective.settings.validate_principals(&users, &groups)?;
    validate_effective(&file, &effective, &users, false).await?;
    let pam = mfa::current(&overlay, &global)?;
    let security_keys = global
        .lines()
        .find_map(|s| s.strip_prefix("pubkeyacceptedalgorithms "))
        .is_some_and(|s| {
            [
                "sk-ssh-ed25519@openssh.com",
                "sk-ecdsa-sha2-nistp256@openssh.com",
            ]
            .iter()
            .all(|algorithm| s.split(',').any(|v| v == *algorithm))
        });
    let sessions = host::sessions(effective.settings.port).await?;
    let history = host::logins().await?;
    let empty = BTreeSet::new();
    for user in &mut users {
        user.allowed = effective.settings.allows(user);
        user.password = effective.settings.password_for(user);
        if !user.allowed || (user.uid == 0 && effective.settings.root == "forced-commands-only") {
            continue;
        }
        if history.iter().any(|login| login.user == user.name) {
            let first = host::keys(user, &effective.paths).await;
            let checked = if first.is_err() {
                host::keys(user, &effective.paths).await
            } else {
                first
            };
            user.fingerprints = match checked {
                Ok(keys) => keys,
                Err(_) => {
                    user.login_reason="Служба чтения не подтвердила основные ключи. Проверьте владельца ~/.ssh и доступность ssh-public.".into();
                    Vec::new()
                }
            };
            user.key = !user.fingerprints.is_empty();
            if let Some((_, hardware)) = host::verified(user, &sessions, &history, 0, &empty) {
                user.verified = true;
                user.security_key = hardware && security_keys;
            }
        }
        if !user.verified || !user.key {
            if user.login_reason.is_empty() {
                user.login_reason = host::login_reason(user, &sessions, &history).into();
            }
            user.mfa_reason = user.login_reason.clone();
        } else if user.uid != 0 && details && user.mfa.is_none() && pam.reason.is_empty() {
            match mfa::prepared(user).await {
                Ok(()) => user.totp_ready = true,
                Err(error) => user.mfa_reason = error.to_string(),
            }
        }
    }
    let stamp = digest(serde_json::to_vec(&(
        host::machine(root)?,
        &main,
        includes,
        digest(&passwd),
        digest(&group),
        &service,
        digest(global),
        &pam.stamp,
    ))?);
    Ok(Snapshot {
        main,
        base,
        overlay,
        effective,
        users,
        groups,
        service,
        sessions,
        history,
        pam,
        security_keys,
        stamp,
    })
}

struct Draft {
    next: host::Document,
    pam: Option<host::Document>,
    desired: Effective,
    users: Vec<Account>,
    summary: String,
    changes: Vec<String>,
    warnings: Vec<String>,
    verify_user: String,
    user: String,
    method: String,
    fingerprint: String,
}

impl Draft {
    fn kind(&self) -> &'static str {
        if self.user.is_empty() {
            "config"
        } else {
            "mfa"
        }
    }
}

async fn draft(root: &Path, current: &Snapshot, mfa_op: bool, data: &Value) -> Result<Draft> {
    let verify_user = text(data, "verify_user")?;
    let backup = current.account(verify_user)?;
    let mut warnings=vec![
        "Не закрывайте текущий сеанс. После применения откройте второе SSH-соединение без повторного использования предыдущего.".to_owned(),
        "Подтвердите новый вход за 180 секунд. Если не успеете, сервер автоматически вернёт исходные настройки.".to_owned(),
    ];
    let bootstrap = backup.uid == 0;
    if bootstrap {
        ensure!(
            !mfa_op && current.prepare_root() && data["changes"] == json!({"managed_keys":true}),
            "Вход root подходит только для первой подготовки ключей Arivo. Для других настроек войдите по постоянному ключу обычного администратора sudo"
        );
        warnings.push("Подтверждение через root добавит только отдельный источник ключей. Права root, способы входа и пароли не изменятся.".into());
    }
    let (candidate, desired, changes, user, method) = if mfa_op {
        ensure!(
            !current.effective.settings.key_only,
            "На сервере задано AuthenticationMethods publickey. Arivo не заменяет ручную схему входа"
        );
        let target = text(data, "user")?;
        let method = text(data, "method")?;
        let (overlay, steps) = mfa::change(current, target, method, verify_user)?;
        warnings.push(format!("Потребуются два новых подключения. Проверьте вход {target} и отдельного администратора {verify_user}."));
        (
            overlay.render(&current.base)?,
            current.effective.clone(),
            steps,
            target,
            method,
        )
    } else {
        let (config, desired, steps) =
            current
                .overlay
                .apply(&current.base, &current.effective, &data["changes"])?;
        (config, desired, steps, "", "")
    };
    if !bootstrap {
        desired.settings.require_recovery(backup)?;
    }
    let admin = current.session(backup)?;
    let sudo = if bootstrap {
        None
    } else {
        let privileges = host::run("/usr/bin/sudo", &["-n", "-l", "-U", verify_user], 5, 32768)
            .await
            .context("Не удалось подтвердить права резервного администратора sudo")?;
        ensure!(
            privileges.lines().any(|s| matches!(
                s.split_ascii_whitespace().collect::<String>().as_str(),
                "(ALL:ALL)ALL" | "(ALL)ALL" | "(ALL:ALL)NOPASSWD:ALL" | "(ALL)NOPASSWD:ALL"
            )),
            "У резервного пользователя нет подтверждённых прав администратора sudo"
        );
        Some(digest(privileges))
    };
    let (overlay, _) = Overlay::extract(&candidate)?;
    let mut users = current.users.clone();
    bind_factors(&mut users, &overlay)?;
    desired
        .settings
        .validate_principals(&users, &current.groups)?;
    ensure!(
        users
            .iter()
            .filter(|u| u.mfa.is_some())
            .all(|u| desired.settings.allows(u)),
        "Изменение заблокирует пользователя с настроенным вторым фактором"
    );
    let pam = mfa::candidate(&current.pam, &overlay)?;
    if bootstrap {
        let mut allowed = current.effective.settings.clone();
        allowed.managed_keys = true;
        ensure!(
            desired.settings == allowed && pam == current.pam.data,
            DRIFT
        );
    }
    if desired.settings.managed_keys && !current.effective.settings.managed_keys {
        host::check_managed()?;
    }
    let firewall = if current.effective.settings.port != desired.settings.port {
        ensure!(
            current.service.port_reason.is_empty(),
            "{}",
            current.service.port_reason
        );
        host::listeners(
            &current.service,
            current.effective.settings.port,
            Some(desired.settings.port),
        )
        .await?;
        warnings.push("Правила сети не меняются. Отдельно проверьте доступность нового TCP-порта у провайдера и не удаляйте старое разрешение до подтверждения.".into());
        Some(host::firewall(root, admin, desired.settings.port).await?)
    } else {
        None
    };
    let next = host::Document {
        text: candidate,
        mode: current.main.mode,
    };
    let scratch = tempfile::Builder::new()
        .prefix("ssh-check-")
        .tempdir_in(root)?;
    let file = scratch.path().join("sshd_config");
    write_atomic(&file, &next.text, 0o600)?;
    host::syntax(&file).await?;
    validate_effective(&file, &desired, &users, true).await?;
    let primary = if mfa_op {
        Some(current.account(user)?)
    } else {
        None
    };
    let fingerprint = digest(serde_json::to_vec(&(
        &current.stamp,
        &next,
        &pam,
        verify_user,
        backup.uid,
        &backup.fingerprints,
        admin.stamp(),
        firewall,
        method,
        user,
        primary.map(|u| (&u.fingerprints, u.uid)),
        sudo,
    ))?);
    let summary = changes.join(". ").chars().take(640).collect();
    Ok(Draft {
        next,
        pam,
        desired,
        users,
        summary,
        changes,
        warnings,
        verify_user: verify_user.into(),
        user: user.into(),
        method: method.into(),
        fingerprint,
    })
}

fn validate_request(op: &str, data: &Value) -> Result<()> {
    let fields = data.as_object().context("Укажите параметры операции SSH")?;
    let supported = match op {
        "ssh-config" => &[][..],
        "ssh-config-plan" => &["verify_user", "changes"][..],
        "ssh-config-apply" => &["verify_user", "changes", "plan", "confirm", "request_id"][..],
        "ssh-mfa-plan" => &["user", "method", "verify_user"][..],
        "ssh-mfa-apply" => &[
            "user",
            "method",
            "verify_user",
            "plan",
            "confirm",
            "request_id",
        ][..],
        "ssh-config-confirm" | "ssh-mfa-confirm" => &["ticket", "confirm", "request_id"][..],
        "ssh-config-revert" | "ssh-mfa-revert" => &["ticket", "request_id"][..],
        _ => bail!("Недоступная операция SSH"),
    };
    ensure!(
        fields.keys().all(|k| supported.contains(&k.as_str())),
        "Неизвестный параметр. Секреты и коды нельзя передавать в Arivo"
    );
    if op.ends_with("-apply") || op.ends_with("-confirm") {
        ensure!(data["confirm"] == true, "Подтвердите изменение SSH");
    }
    Ok(())
}

async fn status(root: &Path) -> Result<Value> {
    let pending = recovery::pending(root)?;
    let mut observed = Value::Null;
    let snapshot = inspect_with(root, pending.is_none(), Some(&mut observed)).await;
    let mut view = match &snapshot {
        Ok(state) => state.public(),
        Err(error) => {
            json!({"available":host::path("/usr/sbin/sshd").is_file(),"editable":false,"reason":error.to_string(),
            "diagnostics":[error.to_string()],"users":[],"groups":[],"settings":Value::Null,"observed":observed,
            "socket":false,"port_editable":false,"port_reason":"Проверьте службу OpenSSH","totp_available":false,
            "totp_reason":"Сначала проверьте условия входа по SSH","mfa_setup":mfa::setup()})
        }
    };
    view["pending"] = if let Some(active) = pending {
        view["editable"] = json!(false);
        active.public(snapshot.as_ref().ok())
    } else {
        Value::Null
    };
    view["last"] = recovery::last(root);
    view["addresses"] = json!(host::addresses().await);
    Ok(view)
}

pub async fn executor(root: &Path, op: &str, data: &Value) -> Result<Value> {
    validate_request(op, data)?;
    if op == "ssh-config" {
        return status(root).await;
    }
    let factor = op.starts_with("ssh-mfa-");
    if op.ends_with("-confirm") || op.ends_with("-revert") {
        let _hold = runtime::lock_raw(root)?;
        recovery::finish(
            root,
            text(data, "ticket")?,
            factor,
            op.ends_with("-confirm"),
        )
        .await?;
        return status(root).await;
    }
    let _hold = runtime::lock(root)?;
    guard(root)?;
    let current = inspect(root, factor && data["method"] == "totp").await?;
    let proposal = draft(root, &current, factor, data).await?;
    if op.ends_with("-plan") {
        return recovery::review(root, &current, &proposal);
    }
    recovery::apply(root, current, proposal, text(data, "plan")?).await?;
    status(root).await
}
