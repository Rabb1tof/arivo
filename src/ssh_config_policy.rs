//! OpenSSH is first-value-wins for most directives. The managed global
//! section precedes the original bytes. Match sections must be at EOF, since
//! Match all does not return the parser to global scope.
use super::*;

pub(super) const SOURCE: &str = "/etc/ssh/arivo-keys/%u-%U";
const STANDARD: [&str; 2] = [".ssh/authorized_keys", ".ssh/authorized_keys2"];
const MARK: &str = "# Arivo SSH policy v1 ";
const END: &str = "# End Arivo SSH policy\n";
const MATCH: &str = "# Arivo SSH user passwords";
pub(super) const INCLUDE: &str = "/etc/ssh/sshd_config.d/*.conf";
const BOUND_GROUP: &str = "Имя группы связано с правилами SSH или их нельзя проверить. Сверьте правила на сервере либо выберите другое имя.";

/// Recreating even an empty group can reactivate an old rule by name.
/// Check both managed and manual policy without returning other SSH names
/// to the caller who has only the Linux account capability.
pub(crate) fn guard_group_reuse(name: &str) -> Result<()> {
    let file = host::path(host::MAIN);
    if !file.is_symlink() && !file.try_exists()? {
        return Ok(());
    }
    let doc = host::read(&file).context(BOUND_GROUP)?;
    let (overlay, body) = Overlay::extract(&doc.text).context(BOUND_GROUP)?;
    let policy = &overlay.policy;
    ensure!(
        !policy
            .allow_groups
            .iter()
            .chain(&policy.deny_groups)
            .flatten()
            .any(|entry| entry == name),
        BOUND_GROUP
    );
    host::includes(body, Some(name)).context(BOUND_GROUP)?;
    Ok(())
}

/// Linux account changes can invalidate a previously approved Match block
/// even without a key in /etc/ssh/arivo-keys. Only protect Arivo's own
/// policy. Never rewrite sshd_config as a side effect of a Linux operation.
pub(crate) fn guard_linux(data: &Value) -> Result<()> {
    let group = match data["action"].as_str() {
        Some("group-delete" | "group-rename") => true,
        Some("user-delete") => false,
        Some("user-edit") if data["login"] == false => false,
        _ => return Ok(()),
    };
    let name = data["name"].as_str().context("Укажите запись Linux")?;
    let path = host::path(host::MAIN);
    if !path.is_symlink() && !path.try_exists()? {
        return Ok(());
    }
    let doc = host::read(&path)
        .context("Перед изменением записи Linux проверьте доступность sshd_config")?;
    if !doc.text.contains(MARK) {
        return Ok(());
    }
    ensure!(
        doc.text.starts_with(MARK),
        "Проверьте изменённый вручную блок правил SSH перед изменением записи Linux"
    );
    let (overlay, _) = Overlay::extract(&doc.text)?;
    let policy = &overlay.policy;
    let listed = |list: &Option<Vec<String>>| list.iter().flatten().any(|entry| entry == name);
    if group {
        ensure!(
            !listed(&policy.allow_groups) && !listed(&policy.deny_groups),
            "Группа {name} указана в правилах SSH. Сначала уберите её из списков групп в настройках SSH и подтвердите новый вход"
        );
    } else {
        ensure!(
            !overlay.factors.contains_key(name),
            "Для {name} настроен второй фактор SSH. Сначала отключите его в карточке пользователя и подтвердите новый вход"
        );
        ensure!(
            !listed(&policy.allow_users)
                && !listed(&policy.deny_users)
                && !policy
                    .password_users
                    .as_ref()
                    .is_some_and(|rules| rules.contains_key(name)),
            "Для {name} есть персональные правила SSH. Сначала уберите запись из списков доступа, верните общий режим пароля и подтвердите новый вход"
        );
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    pub managed_keys: bool,
    #[serde(default)]
    pub key_only: bool,
    pub publickey: bool,
    pub password: bool,
    pub root: String,
    pub port: u16,
    pub allow_users: Vec<String>,
    pub deny_users: Vec<String>,
    pub allow_groups: Vec<String>,
    pub deny_groups: Vec<String>,
    pub password_users: BTreeMap<String, bool>,
}

#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub(super) struct Changes {
    #[serde(skip_serializing_if = "Option::is_none")]
    managed_keys: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    publickey: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key_only: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_users: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deny_users: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_groups: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deny_groups: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    password_users: Option<BTreeMap<String, bool>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum Factor {
    Totp,
    SecurityKey,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    pub uid: u32,
    pub method: Factor,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Overlay {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub factors: BTreeMap<String, Binding>,
    policy: Changes,
    paths: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Account {
    pub name: String,
    pub uid: u32,
    pub groups: BTreeSet<String>,
    pub admin: bool,
    pub key: bool,
    pub verified: bool,
    pub password_verified: bool,
    pub login_reason: String,
    pub mfa: Option<Factor>,
    pub totp_ready: bool,
    pub security_key: bool,
    pub mfa_reason: String,
    #[serde(skip)]
    pub home: PathBuf,
    pub allowed: bool,
    pub password: bool,
    #[serde(skip)]
    pub fingerprints: Vec<String>,
}

#[derive(Clone)]
pub(super) struct Effective {
    pub settings: Settings,
    pub paths: Vec<String>,
}

pub(super) fn legal_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0] != b'-'
        && !matches!(s, "." | "..")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

fn names(values: &[String]) -> Result<()> {
    ensure!(
        values.len() <= 128
            && values.iter().all(|v| legal_name(v))
            && values.iter().collect::<BTreeSet<_>>().len() == values.len(),
        "Выберите до 128 разных локальных имён без шаблонов, адресов и пробелов"
    );
    Ok(())
}

pub(super) fn accounts(passwd: &str, group: &str) -> Result<(Vec<Account>, BTreeSet<String>)> {
    let mut groups = BTreeMap::new();
    let mut gids = BTreeSet::new();
    for line in group.lines().filter(|v| !v.is_empty()) {
        let fields = line.split(':').collect::<Vec<_>>();
        let [name, _, gid, members] = fields.as_slice() else {
            bail!("Не удалось прочитать группы Linux")
        };
        let gid = gid.parse::<u32>()?;
        ensure!(
            legal_name(name)
                && gids.insert(gid)
                && groups.insert((*name).to_owned(), (gid, *members)).is_none(),
            "Неоднозначные имена или номера групп Linux"
        );
    }
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for line in passwd.lines().filter(|l| !l.is_empty()) {
        let fields = line.split(':').collect::<Vec<_>>();
        let [name, _, uid, gid, _, home, shell] = fields.as_slice() else {
            bail!("Не удалось прочитать пользователей Linux")
        };
        let uid = uid.parse::<u32>()?;
        if uid != 0 && !(1000..60000).contains(&uid) {
            continue;
        }
        ensure!(
            legal_name(name)
                && seen.insert(*name)
                && ids.insert(uid)
                && ((uid == 0) == (*name == "root")),
            "Неоднозначная локальная учётная запись"
        );
        if matches!(
            shell.rsplit('/').next().unwrap_or(""),
            "" | "nologin" | "false" | "sync" | "shutdown" | "halt"
        ) || *name == "arivo"
            || name.starts_with("arivo-")
        {
            continue;
        }
        let gid = gid.parse::<u32>()?;
        ensure!(
            gids.contains(&gid),
            "Не удалось подтвердить основную группу пользователя"
        );
        let membership = groups
            .iter()
            .filter(|(_, (n, members))| *n == gid || members.split(',').any(|v| v == *name))
            .map(|(g, _)| g.clone())
            .collect::<BTreeSet<_>>();
        let admin = uid != 0 && membership.contains("sudo");
        rows.push(Account {
            name: (*name).into(),
            uid,
            groups: membership,
            admin,
            key: false,
            verified: false,
            password_verified: false,
            login_reason: String::new(),
            allowed: false,
            password: false,
            fingerprints: Vec::new(),
            mfa: None,
            totp_ready: false,
            security_key: false,
            mfa_reason: String::new(),
            home: PathBuf::from(home),
        });
    }
    ensure!(
        rows.iter().any(|u| u.uid == 0) && rows.len() <= 128 && groups.len() <= 1024,
        "Не удалось безопасно проверить все учётные записи Linux"
    );
    rows.sort_by(|a, b| a.name.cmp(&b.name));
    Ok((rows, groups.into_keys().collect()))
}

impl Settings {
    pub fn allows(&self, user: &Account) -> bool {
        !(user.uid == 0 && self.root == "no")
            && (self.allow_users.is_empty() || self.allow_users.contains(&user.name))
            && !self.deny_users.contains(&user.name)
            && (self.allow_groups.is_empty()
                || self.allow_groups.iter().any(|g| user.groups.contains(g)))
            && !self.deny_groups.iter().any(|g| user.groups.contains(g))
    }

    pub fn password_for(&self, user: &Account) -> bool {
        !self.key_only
            && user.mfa.is_none()
            && self.allows(user)
            && (user.uid != 0 || self.root == "yes")
            && self
                .password_users
                .get(&user.name)
                .copied()
                .unwrap_or(self.password)
    }

    pub fn validate_principals(&self, users: &[Account], groups: &BTreeSet<String>) -> Result<()> {
        for list in [
            &self.allow_users,
            &self.deny_users,
            &self.allow_groups,
            &self.deny_groups,
        ] {
            names(list)?;
        }
        ensure!(
            self.allow_users
                .iter()
                .chain(&self.deny_users)
                .all(|name| users.iter().any(|u| u.name == *name)),
            "В списке SSH есть неизвестный или системный пользователь"
        );
        ensure!(
            self.allow_groups
                .iter()
                .chain(&self.deny_groups)
                .all(|name| groups.contains(name)),
            "В списке SSH есть неизвестная группа"
        );
        ensure!(
            self.allow_users
                .iter()
                .all(|n| !self.deny_users.contains(n))
                && self
                    .allow_groups
                    .iter()
                    .all(|n| !self.deny_groups.contains(n)),
            "Уберите одинаковые имена из разрешений и запретов"
        );
        ensure!(
            self.password_users.len() <= 64
                && self
                    .password_users
                    .keys()
                    .all(|name| users.iter().any(|u| u.uid != 0 && u.name == *name)),
            "Для исключений по паролю выберите до 64 обычных пользователей Linux"
        );
        Ok(())
    }

    pub fn require_recovery(&self, user: &Account) -> Result<()> {
        ensure!(
            user.admin && user.uid != 0 && user.allowed && user.mfa.is_none(),
            "Для контрольного входа нужен другой обычный администратор sudo с доступом по ключу"
        );
        ensure!(user.key && user.verified, "{}", user.login_reason);
        ensure!(
            self.allows(user),
            "Изменение заблокирует SSH выбранного администратора. Проверьте разрешённых пользователей и группы"
        );
        Ok(())
    }
}

fn effective_values(raw: &str, name: &str) -> Vec<String> {
    raw.lines()
        .filter_map(|s| s.split_once(' '))
        .filter(|(k, _)| *k == name)
        .flat_map(|(_, v)| v.split_ascii_whitespace())
        .map(str::to_owned)
        .collect()
}

// A policy which is unsafe to edit can still have readable global defaults.
// Return only known SSH directives, never Match bodies, paths or client data.
pub(super) fn observed(raw: &str) -> Value {
    let toggle = |name| match effective_values(raw, name).as_slice() {
        [v] if v == "yes" => Some(true),
        [v] if v == "no" => Some(false),
        _ => None,
    };
    let methods = effective_values(raw, "authenticationmethods");
    let methods = (!methods.is_empty()
        && methods.len() <= 16
        && methods.iter().all(|text| {
            text.len() <= 96
                && text.split(',').all(|value| {
                    matches!(
                        value,
                        "any"
                            | "publickey"
                            | "password"
                            | "keyboard-interactive"
                            | "keyboard-interactive:pam"
                            | "hostbased"
                            | "gssapi-with-mic"
                            | "none"
                    )
                })
        }))
    .then(|| methods.join(" "));
    let root = match effective_values(raw, "permitrootlogin").as_slice() {
        [v] if matches!(v.as_str(), "without-password" | "prohibit-password") => {
            Some("prohibit-password".to_owned())
        }
        [v] if matches!(v.as_str(), "yes" | "no" | "forced-commands-only") => Some(v.clone()),
        _ => None,
    };
    let ports = effective_values(raw, "port")
        .into_iter()
        .map(|v| v.parse::<u16>().ok().filter(|n| *n > 0))
        .collect::<Option<Vec<_>>>()
        .filter(|v| !v.is_empty() && v.len() <= 64);
    json!({"ports":ports,"methods":methods,"publickey":toggle("pubkeyauthentication"),"password":toggle("passwordauthentication"),
        "interactive":toggle("kbdinteractiveauthentication"),"root":root})
}

pub(super) fn effective(raw: &str, account: Option<&Account>) -> Result<Effective> {
    let field = |key| -> Result<&str> {
        let mut values = raw
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(k, _)| *k == key);
        let value = values
            .next()
            .context("OpenSSH не вернул все необходимые параметры")?
            .1
            .trim();
        ensure!(
            values.next().is_none(),
            "Несколько значений {key} требуют ручной настройки"
        );
        Ok(value)
    };
    let factor = account.and_then(|u| u.mfa);
    let methods = field("authenticationmethods")?;
    let key_only = factor.is_none() && methods == "publickey";
    let scheme = match factor {
        None if key_only => "publickey",
        None => "any",
        Some(Factor::Totp) => "publickey,keyboard-interactive:pam",
        Some(Factor::SecurityKey) => "publickey",
    };
    ensure!(
        methods == scheme,
        "Условия AuthenticationMethods отличаются от ожидаемых. Проверьте правила OpenSSH вручную"
    );
    if factor == Some(Factor::SecurityKey) {
        let options = field("pubkeyauthoptions")?
            .split_ascii_whitespace()
            .collect::<Vec<_>>();
        let algorithms = field("pubkeyacceptedalgorithms")?
            .split(',')
            .collect::<BTreeSet<_>>();
        ensure!(
            options.contains(&"verify-required")
                && algorithms
                    == BTreeSet::from([
                        "sk-ssh-ed25519@openssh.com",
                        "sk-ecdsa-sha2-nistp256@openssh.com"
                    ]),
            "OpenSSH не подтвердил аппаратный ключ с обязательной проверкой пользователя"
        );
    }
    let interactive = if factor == Some(Factor::Totp) {
        ensure!(
            field("usepam")? == "yes",
            "Для одноразового кода требуется PAM"
        );
        "yes"
    } else {
        "no"
    };
    ensure!(
        (field("kbdinteractiveauthentication")? == interactive
            || (key_only && field("kbdinteractiveauthentication")? == "yes"))
            && field("permitemptypasswords")? == "no",
        "Интерактивная аутентификация или пустые пароли требуют ручной проверки SSH"
    );
    let publickey = match field("pubkeyauthentication")? {
        "yes" => true,
        "no" if !key_only && factor.is_none() => false,
        _ => bail!("Проверьте режим входа по ключу и AuthenticationMethods на сервере"),
    };
    ensure!(
        field("strictmodes")? == "yes",
        "Для управления нужна проверка прав SSH (StrictModes)"
    );
    ensure!(
        field("authorizedkeyscommand")? == "none"
            && field("trustedusercakeys")? == "none"
            && field("forcecommand")? == "none"
            && field("chrootdirectory")? == "none",
        "Нестандартные источники ключей, ForceCommand или ChrootDirectory требуют ручной настройки"
    );
    let mut paths = effective_values(raw, "authorizedkeysfile");
    if let Some(user) = account {
        for path in &mut paths {
            if path == &format!("/etc/ssh/arivo-keys/{}-{}", user.name, user.uid) {
                *path = SOURCE.into()
            }
        }
    }
    ensure!(
        paths.iter().any(|p| STANDARD.contains(&p.as_str()))
            && paths
                .iter()
                .all(|p| STANDARD.contains(&p.as_str()) || p == SOURCE)
            && paths.iter().collect::<BTreeSet<_>>().len() == paths.len(),
        "Нестандартный AuthorizedKeysFile. Исходные источники ключей должны сохраниться"
    );
    let root = match field("permitrootlogin")? {
        "without-password" | "prohibit-password" => "prohibit-password",
        value @ ("no" | "yes" | "forced-commands-only") => value,
        _ => bail!("Неизвестный режим входа root"),
    };
    let password = match field("passwordauthentication")? {
        "yes" => true,
        "no" => false,
        _ => bail!("Неизвестный режим входа по паролю"),
    };
    let port = field("port")?.parse::<u16>()?;
    ensure!(port > 0, "Не определён порт SSH");
    Ok(Effective {
        settings: Settings {
            managed_keys: paths.iter().any(|v| v == SOURCE),
            key_only,
            publickey,
            password: password && !key_only,
            root: root.into(),
            port,
            allow_users: effective_values(raw, "allowusers"),
            deny_users: effective_values(raw, "denyusers"),
            allow_groups: effective_values(raw, "allowgroups"),
            deny_groups: effective_values(raw, "denygroups"),
            password_users: BTreeMap::new(),
        },
        paths,
    })
}

pub(super) fn inspect_base(
    text: &str,
    main: bool,
    restriction: &mut Option<&'static str>,
    reused_group: Option<&str>,
) -> Result<bool> {
    let mut include = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with(MARK) || line.starts_with(MATCH) || line.starts_with("# End Arivo SSH")
        {
            bail!("Отметки настройки Arivo изменены вручную. Проверьте sshd_config")
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let name = line
            .split([' ', '\t', '='])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "Не удалось однозначно определить директиву SSH"
        );
        let value = line[name.len()..]
            .trim_start_matches([' ', '\t', '='])
            .split('#')
            .next()
            .unwrap_or("")
            .trim();
        // Keep checking every include and file owner even in read-only mode.
        // Unsupported policy is not permission to load an untrusted source.
        if let Some(group) = reused_group {
            // Wildcards and conditional group selectors cannot prove
            // non-membership for a group which does not currently exist.
            if matches!(name.as_str(), "allowgroups" | "denygroups") {
                ensure!(
                    !value.is_empty()
                        && value
                            .split_ascii_whitespace()
                            .all(|v| legal_name(v) && !v.eq_ignore_ascii_case(group)),
                    BOUND_GROUP
                );
            } else if name == "match" {
                ensure!(!value.to_ascii_lowercase().contains("group"), BOUND_GROUP);
            }
        }
        match name.as_str() {
            "include" => {
                ensure!(
                    main && !include && value == INCLUDE,
                    "Поддерживается только стандартный Include /etc/ssh/sshd_config.d/*.conf"
                );
                include = true;
            }
            "match" => {
                restriction.get_or_insert("Правила Match задают условия для отдельных подключений. Проверьте вход в карточке пользователя. Эти правила меняются на сервере.");
            }
            "allowusers" | "denyusers" | "allowgroups" | "denygroups" => {
                restriction.get_or_insert("Списки доступа SSH настроены вручную. Проверьте разрешения пользователя и его группы на сервере.");
            }
            "authenticationmethods"
                if !matches!(value, "any" | "publickey" | "\"any\"" | "\"publickey\"") =>
            {
                restriction.get_or_insert("На сервере задана собственная схема AuthenticationMethods. Arivo не заменяет эти требования к входу. Проверьте их в sshd_config и sshd_config.d, сохранив требуемые факторы.");
            }
            "loglevel" if !matches!(value.to_ascii_lowercase().as_str(), "info" | "verbose") => {
                restriction.get_or_insert(
                    "Для проверки входа нужен журнал OpenSSH уровня INFO или VERBOSE.",
                );
            }
            _ => {}
        }
    }
    Ok(include)
}

impl Overlay {
    fn parts(&self) -> Result<(String, String)> {
        let yes = |v: bool| if v { "yes" } else { "no" };
        let patch = &self.policy;
        let mut lines = vec![format!("{MARK}{}", serde_json::to_string(self)?)];
        if let Some(port) = patch.port {
            ensure!(port > 0, "Некорректный порт SSH");
            lines.push(format!("Port {port}"));
        }
        if let Some(root) = &patch.root {
            ensure!(
                matches!(root.as_str(), "no" | "prohibit-password"),
                "Для root разрешён только запрет входа или вход по ключу"
            );
            lines.push(format!("PermitRootLogin {root}"));
        }
        if let Some(value) = patch.password {
            lines.push(format!("PasswordAuthentication {}", yes(value)));
        }
        if let Some(value) = patch.publickey {
            lines.push(format!("PubkeyAuthentication {}", yes(value)));
        }
        if let Some(value) = patch.key_only {
            ensure!(!value, "Проверьте управляемое требование ключа SSH");
            // Do not turn a previously excluded interactive, host-based or
            // GSSAPI method into another path when allowing a password.
            lines.push("AuthenticationMethods any".into());
            lines.push("KbdInteractiveAuthentication no".into());
            lines.push("HostbasedAuthentication no".into());
            lines.push("GSSAPIAuthentication no".into());
        }
        if let Some(enabled) = patch.managed_keys {
            ensure!(
                enabled
                    && !self.paths.is_empty()
                    && self.paths.iter().all(|p| STANDARD.contains(&p.as_str())),
                "Нельзя заменить или отключить существующие источники ключей"
            );
            lines.push(format!(
                "AuthorizedKeysFile {} {SOURCE}",
                self.paths.join(" ")
            ));
        }
        for (directive, list) in [
            ("AllowUsers", &patch.allow_users),
            ("DenyUsers", &patch.deny_users),
            ("AllowGroups", &patch.allow_groups),
            ("DenyGroups", &patch.deny_groups),
        ] {
            if let Some(names_list) = list {
                names(names_list)?;
                if !names_list.is_empty() {
                    lines.push(format!("{directive} {}", names_list.join(" ")));
                }
            }
        }
        let mut tail = String::new();
        let entries = patch.password_users.clone().unwrap_or_default();
        if !entries.is_empty() || !self.factors.is_empty() {
            tail.push_str(&format!("\n{MATCH}\n"));
            for (name, factor) in &self.factors {
                ensure!(
                    legal_name(name)
                        && name != "root"
                        && (1000..60000).contains(&factor.uid)
                        && !entries.contains_key(name),
                    "Конфликт настроек второго фактора"
                );
                tail.push_str(&format!(
                    "Match User {name}\n    PasswordAuthentication no\n"
                ));
                tail.push_str(match factor.method {
                    Factor::Totp => "    KbdInteractiveAuthentication yes\n    AuthenticationMethods publickey,keyboard-interactive:pam\n",
                    Factor::SecurityKey => "    KbdInteractiveAuthentication no\n    AuthenticationMethods publickey\n    PubkeyAcceptedAlgorithms sk-ssh-ed25519@openssh.com,sk-ecdsa-sha2-nistp256@openssh.com\n    PubkeyAuthOptions verify-required\n",
                });
            }
            for (name, on) in &entries {
                ensure!(
                    legal_name(name) && name != "root",
                    "Проверьте исключения входа по паролю"
                );
                tail.push_str(&format!(
                    "Match User {name}\n    PasswordAuthentication {}\n",
                    yes(*on)
                ));
            }
            tail.push_str("# End Arivo SSH user passwords\n");
        }
        Ok((format!("{}\n{END}", lines.join("\n")), tail))
    }

    pub fn extract(text: &str) -> Result<(Self, &str)> {
        let Some(line) = text.lines().next().and_then(|s| s.strip_prefix(MARK)) else {
            return Ok((Self::default(), text));
        };
        let owned: Self =
            serde_json::from_str(line).context("Не удалось проверить блок SSH, созданный Arivo")?;
        let (prefix, suffix) = owned.parts()?;
        let base = text
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(&suffix))
            .context("Управляемый блок SSH изменён вручную. Перезапись отменена")?;
        Ok((owned, base))
    }

    pub fn render(&self, base: &str) -> Result<String> {
        let candidate = if self.policy == Changes::default()
            && self.factors.is_empty()
            && self.paths.is_empty()
        {
            base.to_owned()
        } else {
            let (prefix, suffix) = self.parts()?;
            format!("{prefix}{base}{suffix}")
        };
        // A numeric Port can grow even when there is no Arivo block.
        // Recovery must always be able to read back the installed file.
        ensure!(
            candidate.len() <= host::MAX as usize,
            "Конфигурация SSH слишком велика"
        );
        Ok(candidate)
    }

    pub fn overrides(&self) -> BTreeMap<String, bool> {
        self.policy.password_users.clone().unwrap_or_default()
    }

    pub fn apply(
        &self,
        base: &str,
        current: &Effective,
        change: &Value,
        pinned_port: bool,
    ) -> Result<(String, Effective, Vec<String>)> {
        ensure!(
            change
                .as_object()
                .is_some_and(|v| !v.is_empty() && v.values().all(|item| !item.is_null())),
            "Укажите только изменённые параметры SSH"
        );
        let update: Changes =
            serde_json::from_value(change.clone()).context("Проверьте значения настроек SSH")?;
        let replace_requirement = update.key_only == Some(false)
            && current.settings.key_only
            && update.password == Some(true);
        ensure!(
            update.key_only.is_none() || replace_requirement,
            "Подтвердите снятие требования ключа вместе с разрешением пароля"
        );
        ensure!(
            !current.settings.key_only
                || (update.password_users.is_none()
                    && (update.password.is_none() || replace_requirement)),
            "Сервер требует ключ (AuthenticationMethods publickey). Чтобы открыть вход по паролю, отдельно подтвердите замену этого требования."
        );
        if update.publickey.is_some() {
            ensure!(
                change.as_object().is_some_and(|o| o.len() == 1),
                "Измените вход по ключу отдельно. Сначала подтвердите доступ другим способом."
            );
        }
        let mut owned = self.clone();
        let mut next = current.clone();
        let new = &mut next.settings;
        let mut summary = Vec::new();
        let yes = |on| {
            if on {
                "разрешён"
            } else {
                "запрещён"
            }
        };
        if replace_requirement {
            new.key_only = false;
            owned.policy.key_only = Some(false);
            summary.push("Заменить AuthenticationMethods publickey. Разрешить ключ или пароль. Интерактивный вход, доступ по имени хоста и GSSAPI для общего правила будут выключены".into());
        }
        if let Some(value) = update.publickey
            && value != new.publickey
        {
            ensure!(
                new.password && !new.key_only,
                "Сначала разрешите пароль и войдите по нему под администратором sudo"
            );
            if !value {
                ensure!(
                    self.factors.is_empty(),
                    "Вход по ключу требуется для второго фактора. Сначала проверьте настройки MFA."
                );
                summary.push("Отключить вход по ключу для всего сервера, включая root. Файлы ключей останутся на месте".into());
            } else {
                summary.push("Включить вход по ключу. Существующие разрешённые ключи снова смогут использоваться".into());
            }
            owned.policy.publickey = Some(value);
            new.publickey = value;
        }
        if let Some(enabled) = update.managed_keys {
            ensure!(new.publickey, "Сначала включите вход по ключу");
            ensure!(
                enabled,
                "Отключение источников ключей через эту форму запрещено"
            );
            if !new.managed_keys {
                owned.paths = current.paths.clone();
                owned.policy.managed_keys = Some(true);
                next.paths.push(SOURCE.into());
                new.managed_keys = true;
                summary.push(
                    "Добавить отдельный источник ключей Arivo. Постоянные ключи сохранятся".into(),
                );
            }
        }
        if let Some(value) = update.password
            && value != new.password
        {
            summary.push(format!("Вход по паролю по умолчанию будет {}", yes(value)));
            new.password = value;
            owned.policy.password = Some(value);
        }
        if let Some(mode) = update.root
            && mode != new.root
        {
            ensure!(
                matches!(mode.as_str(), "no" | "prohibit-password")
                    && !(new.root == "forced-commands-only" && mode != "no")
                    && !(new.key_only && new.root == "no" && mode != "no"),
                "Для root разрешён запрет входа или вход по ключам без ослабления принудительных команд"
            );
            summary.push(
                if mode == "no" {
                    "Отключить вход root по SSH"
                } else {
                    "Оставить для root только вход по ключу"
                }
                .into(),
            );
            owned.policy.root = Some(mode.clone());
            new.root = mode;
        }
        ensure!(
            new.root != "yes"
                || !new.password
                || change == &json!({"managed_keys":true})
                || (update.publickey.is_some()
                    && current.settings.password
                    && current.settings.root == "yes"),
            "Выберите для root запрет входа или вход только по ключу"
        );
        ensure!(
            new.publickey || new.password,
            "Нельзя отключить одновременно пароль и ключ. Сначала подтвердите альтернативный способ входа."
        );
        if let Some(port) = update.port
            && port != new.port
        {
            ensure!(
                port == 22 || (port >= 1024 && !matches!(port, 8731..=8733 | 28731 | 28732)),
                "Выберите свободный TCP-порт SSH от 1024 до 65535 или порт 22"
            );
            summary.push(format!("Изменить TCP-порт SSH с {} на {port}", new.port));
            new.port = port;
            if !pinned_port {
                owned.policy.port = Some(port);
            }
        }
        if let Some(entries) = update.password_users
            && entries != new.password_users
        {
            for name in entries
                .keys()
                .chain(new.password_users.keys())
                .collect::<BTreeSet<_>>()
            {
                if entries.get(name) != new.password_users.get(name) {
                    summary.push(format!(
                        "Пароль для {name} — {}",
                        entries.get(name).map_or("по общему правилу", |v| yes(*v))
                    ));
                }
            }
            owned.policy.password_users = Some(entries.clone());
            new.password_users = entries;
        }
        for (label, requested, managed, active) in [
            (
                "Разрешённые пользователи",
                update.allow_users,
                &mut owned.policy.allow_users,
                &mut new.allow_users,
            ),
            (
                "Запрещённые пользователи",
                update.deny_users,
                &mut owned.policy.deny_users,
                &mut new.deny_users,
            ),
            (
                "Разрешённые группы",
                update.allow_groups,
                &mut owned.policy.allow_groups,
                &mut new.allow_groups,
            ),
            (
                "Запрещённые группы",
                update.deny_groups,
                &mut owned.policy.deny_groups,
                &mut new.deny_groups,
            ),
        ] {
            if let Some(list) = requested
                && list != *active
            {
                names(&list)?;
                let shown = if list.is_empty() {
                    "убрать ограничение".into()
                } else {
                    list.join(", ")
                };
                summary.push(format!("{label} — {shown}"));
                *managed = Some(list.clone());
                *active = list;
            }
        }
        ensure!(
            !summary.is_empty(),
            "Настройки SSH уже совпадают с выбранными"
        );
        Ok((owned.render(base)?, next, summary))
    }
}
