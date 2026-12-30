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
pub(crate) use host::openssh_version;
#[path = "ssh_config_mfa.rs"]
mod mfa;
#[path = "ssh_config_port.rs"]
mod port;
#[path = "ssh_config_recovery.rs"]
mod recovery;
#[cfg(test)]
#[path = "ssh_config/tests.rs"]
mod tests;
#[cfg(test)]
tokio::task_local! { static TEST_HOST:std::sync::Arc<tests::Fake>; }

const PENDING: &str = "pending-ssh-config";
// OpenSSH 9.1 added the Z suffix to authorized_keys expiry-time.
pub(crate) const UTC_EXPIRY: (u32, u32) = (9, 1);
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
    includes: host::Includes,
    origin: port::Source,
    overlay: Overlay,
    effective: Effective,
    users: Vec<Account>,
    groups: BTreeSet<String>,
    service: host::Service,
    sessions: Vec<host::Session>,
    history: Vec<host::Login>,
    pam: mfa::Pam,
    security_keys: bool,
    timed_keys: bool,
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
        self.users.iter().any(|u| {
            u.admin
                && u.allowed
                && u.mfa.is_none()
                && if self.effective.settings.publickey {
                    u.key && u.verified
                } else {
                    u.password_verified
                }
        })
    }

    // A root login can verify a global change only while its independently
    // installed key remains usable. Account management and MFA are separate.
    fn root_admin(&self) -> Option<&Account> {
        self.users.iter().find(|u| {
            self.effective.settings.publickey
                && u.uid == 0
                && u.name == "root"
                && u.home == Path::new("/root")
                && u.allowed
                && u.mfa.is_none()
                && matches!(
                    self.effective.settings.root.as_str(),
                    "yes" | "prohibit-password"
                )
        })
    }

    fn public(&self) -> Value {
        let root_admin = self.root_admin();
        let verified_root = root_admin.is_some_and(|u| u.key && u.verified);
        let sudo = self.has_admin();
        let eligible = sudo || verified_root;
        let can_draft = root_admin.is_some()
            || self.users.iter().any(|u| {
                u.admin
                    && u.allowed
                    && u.mfa.is_none()
                    && (self.effective.settings.publickey || u.password)
            });
        let prepare_root =
            self.timed_keys && verified_root && !sudo && !self.effective.settings.managed_keys;
        let reason = if eligible {
            ""
        } else if !can_draft {
            "Нет доступного администратора для проверки входа. Сначала подготовьте независимый вход по ключу на сервере."
        } else if !self.effective.settings.publickey {
            "Пока ключи выключены, для проверки нужен открытый вход администратора sudo по паролю. Пароль вводится только в SSH-клиенте."
        } else if root_admin.is_some() {
            "Настройки можно заполнить сейчас. Перед проверкой войдите по постоянному ключу root или администратора sudo и оставьте соединение открытым."
        } else {
            "Настройки можно заполнить сейчас. Перед проверкой войдите по постоянному ключу администратора sudo и оставьте соединение открытым."
        };
        let mut diagnostics = vec![
            "Служба ssh.service запущена. Конфигурация проверена через sshd -t и sshd -T."
                .to_owned(),
        ];
        if self.history.is_empty() {
            diagnostics.push("Журнал текущей загрузки пока не подтвердил ни одного входа. Для применения нужны открытое соединение и запись о нём в журнале SSH.".into());
        }
        if !self.service.port_reason.is_empty() {
            diagnostics.push(self.service.port_reason.clone());
        }
        if !self.timed_keys {
            diagnostics.push("Для выдачи временных ключей Arivo со сроком в UTC нужен OpenSSH 9.1 или новее. Настройки самого сервера проверяются отдельно.".into());
        } else if self.effective.settings.publickey && !self.effective.settings.managed_keys {
            diagnostics.push("Основные файлы SSH остаются на месте. Для выдачи ключей Arivo можно подключить отдельный источник.".into())
            ;
            if !eligible && root_admin.is_some() {
                diagnostics.push("Если на новом сервере есть только root, для подготовки источника подходит открытый сеанс root по уже установленному постоянному ключу. Парольного входа недостаточно.".into())
            }
        }
        json!({"available":true,"editable":eligible,"can_draft":can_draft,"auth_controls":true,"timed_keys":self.timed_keys,"root_admin":root_admin.is_some(),"prepare_root":prepare_root,"reason":reason,"diagnostics":diagnostics,
            "settings":self.effective.settings,"users":self.users,"groups":self.groups,
            "socket":self.service.socket,"port_source":self.service.port_reason.is_empty().then(||self.origin.label()),"port_editable":self.service.port_reason.is_empty(),"port_reason":self.service.port_reason,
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
    let draft_view = observed.is_some() && details;
    let version = host::check_host().await?;
    let file = host::path(host::MAIN);
    let main = host::read(&file)?;
    let (overlay, body) = Overlay::extract(&main.text)?;
    let base = body.to_owned();
    let includes = host::includes(&base, None)?;
    host::syntax(&file).await?;
    let global = host::options(&file, None, 0).await?;
    if let Some(view) = observed {
        *view = policy::observed(&global);
    }
    if let Some(reason) = includes.restriction {
        bail!(reason);
    }
    let mut service = host::service().await?;
    let mut effective = policy::effective(&global, None)?;
    if service
        .activation
        .as_ref()
        .is_some_and(|s| s.port != effective.settings.port)
    {
        service.port_reason =
            "Порты OpenSSH и ssh.socket различаются. Сначала сверьте их на сервере.".into();
    }
    let origin =
        port::Source::inspect(&base, &includes, effective.settings.port).unwrap_or_else(|error| {
            if service.port_reason.is_empty() {
                service.port_reason = error.to_string();
            }
            port::Source::Managed
        });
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
    // A host with no accepted connections since boot has no login record.
    // Its owner may fill the form, but live checks remain mandatory for the
    // plan, apply, and confirmation paths.
    let history = match host::logins().await {
        Ok(entries) => entries,
        Err(_) if draft_view => Vec::new(),
        Err(error) => return Err(error),
    };
    let empty = BTreeSet::new();
    for user in &mut users {
        user.allowed = effective.settings.allows(user);
        user.password = effective.settings.password_for(user);
        user.password_verified =
            host::password_session(user, &sessions, &history, 0, &empty).is_some();
        if !user.allowed || (user.uid == 0 && effective.settings.root == "forced-commands-only") {
            continue;
        }
        if history.iter().any(|login| login.user == user.name) {
            user.fingerprints = match host::keys(user, &effective.paths).await {
                Ok(keys) => keys,
                Err(_) => {
                    user.login_reason="Служба чтения не подтвердила основные ключи. Проверьте владельца ~/.ssh и доступность ssh-public.".into();
                    Vec::new()
                }
            };
            user.key = !user.fingerprints.is_empty();
            if effective.settings.publickey
                && let Some((_, hardware)) = host::verified(user, &sessions, &history, 0, &empty)
            {
                user.verified = true;
                user.security_key = hardware && security_keys;
            }
        }
        if !user.verified || !user.key {
            if !effective.settings.publickey {
                user.login_reason="На сервере выключен вход по ключу. Для проверки выберите администратора sudo с рабочим паролем.".into();
            } else if user.login_reason.is_empty() {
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
        version,
        &main,
        &includes.files,
        digest(&passwd),
        digest(&group),
        &service,
        digest(global),
        &pam.stamp,
    ))?);
    Ok(Snapshot {
        main,
        base,
        includes,
        origin,
        overlay,
        effective,
        users,
        groups,
        service,
        sessions,
        history,
        pam,
        security_keys,
        timed_keys: version >= UTC_EXPIRY,
        stamp,
    })
}

struct PortUpdate {
    edit: Option<port::Edit>,
    control: String,
    socket: Option<port::Socket>,
    manual: bool,
    firewall: String,
}

struct Draft {
    next: host::Document,
    port: Option<PortUpdate>,
    pam: Option<host::Document>,
    desired: Effective,
    users: Vec<Account>,
    summary: String,
    changes: Vec<String>,
    warnings: Vec<String>,
    verify_user: String,
    verify_password: bool,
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

async fn sudo_stamp(user: &str) -> Result<String> {
    let privileges = host::run("/usr/bin/sudo", &["-n", "-l", "-U", user], 8, 32768)
        .await
        .context("Не удалось подтвердить права резервного администратора sudo")?;
    ensure!(
        privileges.lines().any(|s| matches!(
            s.split_ascii_whitespace().collect::<String>().as_str(),
            "(ALL:ALL)ALL" | "(ALL)ALL" | "(ALL:ALL)NOPASSWD:ALL" | "(ALL)NOPASSWD:ALL"
        )),
        "У резервного пользователя нет подтверждённых прав администратора sudo"
    );
    Ok(digest(privileges))
}

async fn draft(root: &Path, current: &Snapshot, mfa_op: bool, data: &Value) -> Result<Draft> {
    let verify_user = text(data, "verify_user")?;
    let backup = current.account(verify_user)?;
    let mut warnings=vec![
        "Не закрывайте текущий сеанс. После применения откройте второе SSH-соединение без повторного использования предыдущего.".to_owned(),
        "Подтвердите новый вход за 180 секунд. Если не успеете, сервер автоматически вернёт исходные настройки.".to_owned(),
    ];
    let via_root = backup.uid == 0;
    let bootstrap = via_root && data["changes"].get("managed_keys").is_some();
    if via_root {
        ensure!(
            !mfa_op,
            "Для проверки второго фактора нужен отдельный обычный администратор sudo"
        );
        ensure!(
            current.root_admin().is_some() && backup.key && backup.verified,
            "Оставьте открытым вход root по постоянному ключу из основного файла пользователя"
        );
        if bootstrap {
            ensure!(
                data["changes"] == json!({"managed_keys":true}),
                "Подключите источник ключей отдельно от остальных изменений SSH"
            );
            warnings.push("Подтверждение через root добавит только отдельный источник ключей. Права root, способы входа и пароли не изменятся.".into());
        } else {
            warnings.push("Для подтверждения нужен новый вход root по постоянному ключу. Не закрывайте исходное подключение до проверки.".into());
        }
    }
    let (mut candidate, desired, changes, user, method) = if mfa_op {
        ensure!(
            current.effective.settings.publickey && !current.effective.settings.key_only,
            "Для второго фактора включите ключи и проверьте общее требование AuthenticationMethods"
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
        let (config, desired, steps) = current.overlay.apply(
            &current.base,
            &current.effective,
            &data["changes"],
            !matches!(current.origin, port::Source::Managed),
        )?;
        (config, desired, steps, "", "")
    };
    let verify_password = !current.effective.settings.publickey || !desired.settings.publickey;
    if current.effective.settings.password != desired.settings.password && desired.settings.password
    {
        warnings.push("Пароль станет самостоятельным способом входа для разрешённых пользователей с паролем Linux. Проверьте индивидуальные исключения. Пароль root не включается.".into());
    }
    let admin = if verify_password {
        ensure!(
            !mfa_op && !via_root && desired.settings.password_for(backup),
            "Нужен обычный администратор sudo, которому разрешён вход по паролю до и после изменения. Нельзя отключить ключи при единственном входе root."
        );
        warnings.push("Для подтверждения войдите в новом окне SSH-клиента по паролю этого администратора. Подтвердить изменение старым сеансом или входом по ключу нельзя.".into());
        if !desired.settings.publickey && current.effective.settings.publickey {
            let affected = current
                .users
                .iter()
                .filter(|u| u.allowed && !desired.settings.password_for(u))
                .count();
            warnings.push(format!("Пользователей без разрешения на пароль — {affected}. После отключения ключей они не смогут войти. Проверьте также наличие пароля у остальных. Ключи Arivo не удаляются."));
        }
        host::password_session(backup,&current.sessions,&current.history,0,&BTreeSet::new())
            .context("Сначала войдите по паролю администратора sudo в отдельном SSH-клиенте и оставьте сеанс открытым. Не передавайте пароль в панель.")?
    } else {
        if via_root {
            ensure!(
                desired.settings.allows(backup)
                    && matches!(desired.settings.root.as_str(), "yes" | "prohibit-password"),
                "Изменение закроет контрольный вход root. Выберите другого администратора sudo и проверьте его подключение."
            );
        } else {
            desired.settings.require_recovery(backup)?;
        }
        current.session(backup)?
    };
    let sudo = if via_root {
        None
    } else {
        Some(sudo_stamp(verify_user).await?)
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
        ensure!(
            current.timed_keys,
            "Для подключения источника временных ключей Arivo нужен OpenSSH 9.1 или новее с поддержкой срока действия в UTC"
        );
        host::check_managed()?;
    }
    let port = if current.effective.settings.port != desired.settings.port {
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
        let edit = current
            .origin
            .edit(current, &mut candidate, desired.settings.port)?;
        let (firewall, manual) = host::firewall(root, admin, desired.settings.port).await?;
        warnings.push(format!(
            "Файл настройки порта — {}. После переключения подключитесь к порту {}.",
            current.origin.label(),
            desired.settings.port
        ));
        warnings.push(if manual {
            "UFW выключен или не установлен. Проверьте доступ к новому порту во всех сетевых экранах, включая правила провайдера. Сохраните разрешение старого порта до подтверждения.".into()
        } else {
            "Для текущего адреса найдено разрешение UFW. Проверьте также доступ у провайдера и не удаляйте старое разрешение до подтверждения.".into()
        });
        if current.service.activation.is_some() {
            warnings.push("Порт принимает ssh.socket. Потребуется перезапуск слушателя и ssh.service. Новые подключения могут ненадолго прерваться.".into());
        }
        warnings.push("Сетевые правила и Fail2ban не изменяются. После подтверждения сверьте порт защиты SSH. Держите доступной отдельную консоль.".into());
        Some(PortUpdate {
            edit,
            control: admin.stamp(),
            socket: current.service.activation.clone(),
            manual,
            firewall,
        })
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
    let file = port::validation_file(
        scratch.path(),
        &next.text,
        port.as_ref()
            .and_then(|v| v.edit.as_ref())
            .map(|e| (e.name.as_str(), &e.after)),
    )?;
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
        verify_password,
        port.as_ref().map(|p| {
            (
                &p.firewall,
                p.manual,
                p.edit.as_ref().map(|e| (&e.name, &e.after)),
            )
        }),
        method,
        user,
        primary.map(|u| (&u.fingerprints, u.uid)),
        sudo,
    ))?);
    let summary = changes.join(". ").chars().take(640).collect();
    Ok(Draft {
        next,
        port,
        pam,
        desired,
        users,
        summary,
        changes,
        warnings,
        verify_user: verify_user.into(),
        verify_password,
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
        "ssh-config-apply" => &[
            "verify_user",
            "changes",
            "plan",
            "confirm",
            "request_id",
            "verified_network",
        ][..],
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
    if proposal.port.is_some() {
        ensure!(
            data["verified_network"] == true,
            "Проверьте доступ к новому порту и консоли восстановления, затем подтвердите смену порта"
        );
    } else {
        ensure!(
            data.get("verified_network").is_none(),
            "Сначала выберите новый порт SSH"
        );
    }
    recovery::apply(root, current, proposal, text(data, "plan")?).await?;
    status(root).await
}
