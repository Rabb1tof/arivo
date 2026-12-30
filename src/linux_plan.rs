//! One allowlisted shadow-utils invocation per reviewed change. Neither
//! commands, UIDs, GIDs, filesystem paths nor passwords come from the client.
use super::*;

async fn require_absent(
    deadline: tokio::time::Instant,
    query: impl Future<Output = std::io::Result<std::process::ExitStatus>>,
) -> Result<()> {
    let status = tokio::time::timeout_at(deadline, query)
        .await
        .context(
            "Проверка NSS заняла больше 12 секунд. Проверьте службу каталогов и повторите попытку.",
        )?
        .context("Не удалось запустить getent для проверки NSS")?;
    ensure!(
        status.code() == Some(2),
        crate::problem::LINUX_NAME
            .describe("Имя или номер уже используется системой либо недоступна проверка NSS")
    );
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn nss_accepts_only_an_explicit_not_found_result_before_the_deadline() {
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};
    let now = tokio::time::Instant::now();
    for code in [0, 1, 2, 3] {
        let reply = async { Ok(ExitStatus::from_raw(code << 8)) };
        assert_eq!(
            require_absent(now + std::time::Duration::from_secs(1), reply)
                .await
                .is_ok(),
            code == 2
        );
    }
    let err = require_absent(now, std::future::pending())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("NSS"));
    assert!(
        require_absent(now + std::time::Duration::from_secs(1), async {
            Err(std::io::ErrorKind::NotFound.into())
        })
        .await
        .is_err()
    );
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    action: String,
    name: String,
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    next_name: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    login: Option<bool>,
    #[serde(default)]
    prepared: Option<i64>,
    #[serde(default, rename = "request_id")]
    _id: Option<uuid::Uuid>,
    #[serde(default, rename = "plan")]
    _plan: Option<String>,
    #[serde(default, rename = "confirm")]
    _confirm: Option<bool>,
    #[serde(default, rename = "confirm_name")]
    _confirm_name: Option<String>,
}

pub(super) struct Change {
    pub binary: &'static str,
    pub args: Vec<String>,
    pub desired: Registry,
    target: String,
    number: u32,
    previous_gid: Option<u32>,
    summary: String,
    notice: String,
}

impl Request {
    fn validate(&self) -> Result<()> {
        ensure!(
            directory::allowed(&self.name),
            crate::problem::LINUX_NAME.describe(BLOCKED)
        );
        let action = self.action.as_str();
        let user = matches!(action, "user-create" | "user-edit");
        let grouped = matches!(action, "user-create" | "join" | "leave");
        ensure!(
            self.login.is_some() == user
                && (user || self.label.is_none())
                && self.next_name.is_some() == (action == "group-rename")
                && self.group.is_some() == grouped,
            "Проверьте поля для выбранного действия"
        );
        if let Some(label) = &self.label {
            ensure!(
                label.chars().count() <= 64
                    && !label.to_ascii_uppercase().contains("PRIVATE KEY")
                    && label
                        .chars()
                        .all(|c| c.is_alphanumeric() || " ._-".contains(c)),
                "В описании допустимы буквы, цифры, пробел, точка, дефис и подчёркивание"
            );
        }
        Ok(())
    }
}

impl Live {
    fn number(&self, reg: &Registry, user: bool) -> Result<u32> {
        let (min, max) = if user {
            self.uid_bounds
        } else {
            self.gid_bounds
        };
        let mut last = if user { reg.last_uid } else { reg.last_gid };
        for id in self
            .users
            .iter()
            .map(|u| if user { u.uid } else { u.gid })
            .chain(self.groups.iter().filter(|_| !user).map(|g| g.gid))
        {
            if (min..=max).contains(&id) {
                last = last.max(id)
            }
        }
        let busy = if user {
            &self.busy_users
        } else {
            &self.busy_groups
        };
        (min.max(last.saturating_add(1))..=max)
            .find(|n| !busy.contains(n) && !self.protected.contains(&n.to_string()))
            .context("Нет свободного безопасного UID или GID. Проверьте диапазоны на сервере")
    }

    fn reserve(&self, reg: &mut Registry, name: &str, id: u32, reuse: bool) -> Result<()> {
        self.check_name(name, id)?;
        ensure!(
            !self.occupied.contains(name)
                && !self.users.iter().any(|u| u.user.eq_ignore_ascii_case(name))
                && !self
                    .groups
                    .iter()
                    .any(|g| g.group.eq_ignore_ascii_case(name) || g.members.contains(name)),
            crate::problem::NAME_TAKEN.describe(
                "Имя Linux занято записью, участником группы или каталогом. Выберите другое имя"
            )
        );
        if reuse {
            ensure!(reg.names.contains(name), DRIFT);
        } else {
            ensure!(
                reg.names.insert(name.into()),
                crate::problem::NAME_TAKEN.describe("Имя уже использовалось. Выберите другое имя, чтобы не передать доступ от прежней записи")
            );
        }
        Ok(())
    }

    fn previous_group(&self, reg: &Registry, name: &str, gid: u32) -> Result<Option<u32>> {
        let Some(&old) = reg.removed_groups.get(name) else {
            ensure!(
                !reg.names.contains(name),
                crate::problem::NAME_TAKEN.describe("Имя зарезервировано. Реестр не подтверждает удаление именно группы. Выберите новое имя. Это возможно после переименования, прерванной операции или обновления старой версии")
            );
            return Ok(None);
        };
        self.check_name(name, old)?;
        ensure!(
            (20000..60000).contains(&old)
                && old <= reg.last_gid
                && old < gid
                && !self.busy_groups.contains(&old)
                && !self.passwords.contains_key(name)
                && !self.keys.contains(name)
                && !self.homes.contains_key(name)
                && !reg.password_set.contains(name)
                && !self
                    .users
                    .iter()
                    .chain(reg.users.values())
                    .any(|u| u.user.eq_ignore_ascii_case(name) || u.gid == old)
                && !self.groups.iter().chain(reg.groups.values()).any(|g| g
                    .group
                    .eq_ignore_ascii_case(name)
                    || g.gid == old
                    || g.members.contains(name)),
            crate::problem::NAME_TAKEN.describe("Прежнее имя или GID связаны с записью, процессом или правами. Выберите другое имя группы")
        );
        Ok(Some(old))
    }

    pub(super) fn plan(&self, reg: &Registry, r: &Request) -> Result<Change> {
        ensure!(self.unavailable.is_empty(), "{}", self.unavailable);
        r.validate()?;
        let name = r.name.as_str();
        let mut desired = reg.clone();
        let label = r.label.as_deref().unwrap_or_default().trim();
        let shell = if r.login == Some(true) {
            SHELL
        } else {
            NO_SHELL
        };
        let group = r.group.as_deref().unwrap_or_default();
        let mut target = name.to_owned();
        let number;
        let mut previous_gid = None;
        let home = home(name);
        let (binary, args, summary, notice) = match r.action.as_str() {
            "group-create" => {
                let gid = self.number(reg, false)?;
                previous_gid = self.previous_group(reg, name, gid)?;
                self.reserve(&mut desired, name, gid, previous_gid.is_some())?;
                desired.removed_groups.remove(name);
                desired.groups.insert(
                    name.into(),
                    Group {
                        group: name.into(),
                        gid,
                        members: BTreeSet::new(),
                    },
                );
                desired.last_gid = gid;
                number = gid;
                let (summary, notice) = if let Some(old) = previous_gid {
                    (format!("Создать группу {name} заново · прежний GID {old} · новый GID {gid}"),
                     "Новая группа будет пустой. Старые файлы сохранят прежний GID. Проверьте программы и правила доступа по имени группы. Они могут дать права будущим участникам.".into())
                } else {
                    (format!("Создать группу {name} · GID {gid}"),
                     "Появится пустая локальная группа Linux. Её можно назначить основной или дополнительной.".into())
                };
                (
                    "/usr/sbin/groupadd",
                    vec!["--gid".into(), gid.to_string(), "--".into(), name.into()],
                    summary,
                    notice,
                )
            }
            "group-rename" | "group-delete" => {
                let g = self.group(reg, name)?;
                self.unused(g)?;
                number = g.gid;
                desired.groups.remove(name);
                if let Some(new) = &r.next_name {
                    self.reserve(&mut desired, new, g.gid, false)?;
                    desired.groups.insert(
                        new.clone(),
                        Group {
                            group: new.clone(),
                            ..g.clone()
                        },
                    );
                    target = new.clone();
                    ("/usr/sbin/groupmod",vec!["--new-name".into(),new.clone(),"--".into(),name.into()],
                     format!("Переименовать группу {name} в {new} · GID {number}"),
                     "Числовой GID и права на файлы сохранятся. Обновите настройки программ, в которых указано старое имя.".into())
                } else {
                    ensure!(
                        desired.names.contains(name) && !desired.removed_groups.contains_key(name),
                        DRIFT
                    );
                    desired.removed_groups.insert(name.to_owned(), number);
                    ("/usr/sbin/groupdel",vec!["--".into(),name.into()],
                     format!("Удалить группу {name} · GID {number}"),
                     "Группа пуста. Файлы останутся со старым числовым GID. Не назначайте его другой группе вручную.".into())
                }
            }
            "user-create" => {
                let g = self.group(reg, group)?;
                let uid = self.number(reg, true)?;
                self.reserve(&mut desired, name, uid, false)?;
                desired.users.insert(
                    name.into(),
                    User {
                        user: name.into(),
                        uid,
                        gid: g.gid,
                        label: label.into(),
                        shell: shell.into(),
                        home: home.clone(),
                    },
                );
                desired.last_uid = uid;
                number = uid;
                (
                    "/usr/sbin/useradd",
                    vec![
                        "--uid".into(),
                        uid.to_string(),
                        "--gid".into(),
                        g.group.clone(),
                        "--no-user-group".into(),
                        "--home-dir".into(),
                        home.display().to_string(),
                        "--create-home".into(),
                        "--skel".into(),
                        Path::new(HOMES).join(EMPTY_SKEL).display().to_string(),
                        "-K".into(),
                        "UMASK=077".into(),
                        "--shell".into(),
                        shell.into(),
                        "--comment".into(),
                        label.into(),
                        "--".into(),
                        name.into(),
                    ],
                    format!(
                        "Создать пользователя {name} · UID {uid} · группа {group} (GID {})",
                        g.gid
                    ),
                    format!(
                        "Каталог {}. Оболочка {shell}. Пароль не задаётся. Доступ по SSH и вход в панель оформляются отдельно.",
                        home.display()
                    ),
                )
            }
            "user-edit" => {
                let u = self.user(reg, name)?;
                let label = if r.label.is_some() { label } else { &u.label };
                ensure!(
                    label != u.label || shell != u.shell,
                    "Поля пользователя не изменились"
                );
                number = u.uid;
                desired.users.insert(
                    name.into(),
                    User {
                        label: label.into(),
                        shell: shell.into(),
                        ..u.clone()
                    },
                );
                (
                    "/usr/sbin/usermod",
                    vec![
                        "--comment".into(),
                        label.into(),
                        "--shell".into(),
                        shell.into(),
                        "--".into(),
                        name.into(),
                    ],
                    format!("Изменить пользователя {name} · UID {number}"),
                    format!(
                        "Оболочка {} → {shell}. Обновится описание. Право на интерактивную оболочку не определяет все виды входа. UID, группы и файлы сохранятся.",
                        u.shell
                    ),
                )
            }
            "join" | "leave" => {
                let u = self.user(reg, name)?;
                let g = self.group(reg, group)?;
                number = u.uid;
                ensure!(u.gid != g.gid, "Нельзя менять основную группу пользователя");
                let add = r.action == "join";
                let people = &mut desired.groups.get_mut(group).context(DRIFT)?.members;
                ensure!(
                    if add {
                        people.insert(name.into())
                    } else {
                        people.remove(name)
                    },
                    "Состав группы уже другой. Обновите список"
                );
                let (arg, verb, impact) = if add {
                    (
                        "--add",
                        "Добавить в группу",
                        "При следующем входе пользователь получит права этой группы, в том числе к доступным ей файлам.",
                    )
                } else {
                    (
                        "--delete",
                        "Исключить из группы",
                        "При следующем входе пользователь потеряет права этой группы. Основная группа и личные файлы сохранятся.",
                    )
                };
                (
                    "/usr/bin/gpasswd",
                    vec![arg.into(), name.into(), group.into()],
                    format!("{verb} {group} (GID {}) · {name} (UID {number})", g.gid),
                    impact.into(),
                )
            }
            "user-delete" => {
                let u = self.user(reg, name)?;
                number = u.uid;
                desired.users.remove(name);
                desired.password_set.remove(name);
                let mut count = 0;
                for g in desired.groups.values_mut() {
                    if g.members.remove(name) {
                        count += 1
                    }
                }
                (
                    "/usr/sbin/userdel",
                    vec!["--".into(), name.into()],
                    format!("Удалить пользователя {name} · UID {number}"),
                    format!(
                        "Вход по этой записи прекратится. Дополнительных групп будет снято · {count}. Каталог {} и файлы сохранятся с UID {number}. Не выдавайте этот UID повторно.",
                        home.display()
                    ),
                )
            }
            _ => bail!("Выберите допустимое действие Linux"),
        };
        Ok(Change {
            binary,
            args,
            desired,
            target,
            number,
            previous_gid,
            summary,
            notice,
        })
    }
}

impl Change {
    pub(super) fn guard_reuse(&self) -> Result<()> {
        if self.previous_gid.is_some() {
            crate::ssh_config::guard_group_reuse(&self.target)?;
        }
        Ok(())
    }

    pub(super) async fn check_nss(&self, r: &Request) -> Result<()> {
        if !matches!(
            r.action.as_str(),
            "user-create" | "group-create" | "group-rename"
        ) {
            return Ok(());
        }
        if r.action == "user-create" {
            let file = Path::new("/etc/ssh/arivo-keys").join(format!("{}-{}", r.name, self.number));
            ensure!(
                matches!(fs::symlink_metadata(file),Err(e) if e.kind()==std::io::ErrorKind::NotFound),
                "Обнаружена прежняя запись для ключей SSH. Проверьте сервер до создания пользователя"
            );
        }
        let mut checks = vec![
            ("passwd", self.target.clone()),
            ("group", self.target.clone()),
        ];
        if let Some(old) = self.previous_gid {
            checks.push(("group", old.to_string()));
        }
        if r.action != "group-rename" {
            checks.push((
                if r.action == "user-create" {
                    "passwd"
                } else {
                    "group"
                },
                self.number.to_string(),
            ));
        }
        // Share the time budget of up to four NSS lookups. Starting a cold
        // directory service may take longer than any subsequent lookup.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(12);
        for (database, id) in checks {
            let mut query = program("/usr/bin/getent");
            query
                .args([database, &id])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            require_absent(deadline, query.status()).await?;
        }
        Ok(())
    }

    pub(super) fn review(&self, reg: &Registry, live: &Live, r: &Request) -> Result<Value> {
        let current = now();
        let prepared = r.prepared.unwrap_or(current);
        ensure!(
            prepared <= current && prepared > current - 900,
            "Прошло более 15 минут. Проверьте изменения Linux заново"
        );
        let label = self.desired.users.get(&r.name).map(|u| &u.label);
        let operation = if matches!(r.action.as_str(), "user-delete" | "group-delete") {
            "linux-account-delete"
        } else {
            "linux-account-apply"
        };
        let plan = digest(serde_json::to_vec(&(
            operation,
            &r.action,
            prepared,
            &self.args,
            &live.stamp,
            live.homes.get(&r.name),
            reg,
            &self.desired,
        ))?);
        Ok(
            json!({"plan":plan,"prepared":prepared,"operation":operation,"name":r.name,"label":label,
            "object":self.target,"summary":self.summary,"notice":self.notice,"number":self.number,"previous_gid":self.previous_gid}),
        )
    }

    pub(super) fn verify(&self, before: &Live, after: &Live, r: &Request) -> Result<()> {
        const FAIL: &str = "Не удалось подтвердить результат в Linux. Проверьте состояние на сервере перед повтором";
        ensure!(after.unavailable.is_empty(), FAIL);
        match r.action.as_str() {
            "group-delete" | "group-rename" => {
                ensure!(!after.groups.iter().any(|g| g.group == r.name), FAIL);
                if r.action == "group-rename" {
                    after.group(&self.desired, &self.target).context(FAIL)?;
                } else {
                    ensure!(!after.groups.iter().any(|g| g.gid == self.number), FAIL)
                }
            }
            "group-create" => {
                after.group(&self.desired, &self.target).context(FAIL)?;
            }
            "user-delete" => {
                ensure!(
                    !after
                        .users
                        .iter()
                        .any(|u| u.user == r.name || u.uid == self.number)
                        && !after.groups.iter().any(|g| g.members.contains(&r.name))
                        && before.homes.get(&r.name) == after.homes.get(&r.name),
                    FAIL
                );
                for g in before.groups.iter().filter(|g| g.members.contains(&r.name)) {
                    after.group(&self.desired, &g.group).context(FAIL)?;
                }
            }
            _ => {
                after.user(&self.desired, &r.name).context(FAIL)?;
                if let Some(name) = &r.group {
                    after.group(&self.desired, name).context(FAIL)?;
                }
                if r.action != "user-create" {
                    ensure!(before.homes.get(&r.name) == after.homes.get(&r.name), FAIL);
                }
            }
        }
        Ok(())
    }
}
