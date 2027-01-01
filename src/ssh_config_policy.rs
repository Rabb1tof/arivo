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
const BOUND_GROUP: crate::language::Msg = crate::language::Msg("server.ssh.bound_group");

// Pre-0.19 readers reject either new field, including an explicit
// publickey=true after the administrator has restored key sign-in.
// This read-only check never invokes sshd or rewrites its configuration.
pub(crate) fn rollback_compatible(target: &str) -> bool {
    if crate::fleet::Fleet::at_least(target, (0, 19, 0)) {
        return true;
    }
    let file = host::path(host::MAIN);
    if !file.is_symlink() && matches!(file.try_exists(), Ok(false)) {
        return true;
    }
    host::read(&file).is_ok_and(|doc| {
        Overlay::extract(&doc.text).is_ok_and(|(active, _)| {
            active.policy.publickey.is_none() && active.policy.key_only.is_none()
        })
    })
}

/// Recreating even an empty group can reactivate an old rule by name.
/// Check both managed and manual policy without returning other SSH names
/// to the caller who has only the Linux account capability.
pub(crate) fn guard_group_reuse(name: &str) -> Result<()> {
    let file = host::path(host::MAIN);
    if !file.is_symlink() && !file.try_exists()? {
        return Ok(());
    }
    let doc = host::read(&file).map_err(|error| BOUND_GROUP.because(error))?;
    let (overlay, body) =
        Overlay::extract(&doc.text).map_err(|error| BOUND_GROUP.because(error))?;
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
    host::includes(body, Some(name)).map_err(|error| BOUND_GROUP.because(error))?;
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
    let name = data["name"]
        .as_str()
        .ok_or(crate::language::Msg("server.ssh.linux_entry"))?;
    let path = host::path(host::MAIN);
    if !path.is_symlink() && !path.try_exists()? {
        return Ok(());
    }
    let doc = host::read(&path)
        .map_err(|error| crate::language::Msg("server.ssh.config_access").because(error))?;
    if !doc.text.contains(MARK) {
        return Ok(());
    }
    ensure!(
        doc.text.starts_with(MARK),
        crate::language::Msg("server.ssh.manual_policy")
    );
    let (overlay, _) = Overlay::extract(&doc.text)?;
    let policy = &overlay.policy;
    let listed = |list: &Option<Vec<String>>| list.iter().flatten().any(|entry| entry == name);
    if group {
        ensure!(
            !listed(&policy.allow_groups) && !listed(&policy.deny_groups),
            crate::language::Text {
                key: "server.checks.group",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
    } else {
        ensure!(
            !overlay.factors.contains_key(name),
            crate::language::Text {
                key: "server.checks.mfa",
                args: serde_json::json!({"name": name.to_string()})
            }
        );
        ensure!(
            !listed(&policy.allow_users)
                && !listed(&policy.deny_users)
                && !policy
                    .password_users
                    .as_ref()
                    .is_some_and(|rules| rules.contains_key(name)),
            crate::language::Text {
                key: "server.checks.ssh_rules",
                args: serde_json::json!({"name": name.to_string()})
            }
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
    #[serde(skip)]
    pub login_reason: Option<Text>,
    pub mfa: Option<Factor>,
    pub totp_ready: bool,
    pub security_key: bool,
    #[serde(skip)]
    pub mfa_reason: Option<Text>,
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

// Keep each presentation within Text::from_server's 4 KiB bound. Names
// are at most 64 ASCII bytes. The actual policy list is never split.
pub(super) fn access_list(label: Msg, values: &[String], changes: &mut Vec<Text>) {
    let item = |names: Text| Text {
        key: "server.ssh_policy.list",
        args: json!({"field":label.presentation(),"names":names}),
    };
    if values.is_empty() {
        changes.push(item(Msg("server.ssh_policy.unrestricted").into()));
    } else {
        changes.extend(
            values
                .chunks(48)
                .map(|part| item(Text::literal(part.join(", ")))),
        );
    }
}

fn names(values: &[String]) -> Result<()> {
    ensure!(
        values.len() <= 128
            && values.iter().all(|v| legal_name(v))
            && values.iter().collect::<BTreeSet<_>>().len() == values.len(),
        crate::language::Msg("server.ssh.names")
    );
    Ok(())
}

pub(super) fn accounts(passwd: &str, group: &str) -> Result<(Vec<Account>, BTreeSet<String>)> {
    let mut groups = BTreeMap::new();
    let mut gids = BTreeSet::new();
    for line in group.lines().filter(|v| !v.is_empty()) {
        let fields = line.split(':').collect::<Vec<_>>();
        let [name, _, gid, members] = fields.as_slice() else {
            bail!(crate::language::Msg("server.ssh.read_groups"))
        };
        let gid = gid.parse::<u32>()?;
        ensure!(
            legal_name(name)
                && gids.insert(gid)
                && groups.insert((*name).to_owned(), (gid, *members)).is_none(),
            crate::language::Msg("server.ssh.duplicate_groups")
        );
    }
    let mut rows = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for line in passwd.lines().filter(|l| !l.is_empty()) {
        let fields = line.split(':').collect::<Vec<_>>();
        let [name, _, uid, gid, _, home, shell] = fields.as_slice() else {
            bail!(crate::language::Msg("server.ssh.read_users"))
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
            crate::language::Msg("server.ssh.duplicate_account")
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
            crate::language::Msg("server.ssh.group_confirm")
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
            login_reason: None,
            allowed: false,
            password: false,
            fingerprints: Vec::new(),
            mfa: None,
            totp_ready: false,
            security_key: false,
            mfa_reason: None,
            home: PathBuf::from(home),
        });
    }
    ensure!(
        rows.iter().any(|u| u.uid == 0) && rows.len() <= 128 && groups.len() <= 1024,
        crate::language::Msg("server.ssh.not_all")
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
            crate::language::Msg("server.ssh.unknown_user")
        );
        ensure!(
            self.allow_groups
                .iter()
                .chain(&self.deny_groups)
                .all(|name| groups.contains(name)),
            crate::language::Msg("server.ssh.unknown_group")
        );
        ensure!(
            self.allow_users
                .iter()
                .all(|n| !self.deny_users.contains(n))
                && self
                    .allow_groups
                    .iter()
                    .all(|n| !self.deny_groups.contains(n)),
            crate::language::Msg("server.ssh.overlap")
        );
        ensure!(
            self.password_users.len() <= 64
                && self
                    .password_users
                    .keys()
                    .all(|name| users.iter().any(|u| u.uid != 0 && u.name == *name)),
            crate::language::Msg("server.ssh.exception_limit")
        );
        Ok(())
    }

    pub fn require_recovery(&self, user: &Account) -> Result<()> {
        ensure!(
            user.admin && user.uid != 0 && user.allowed && user.mfa.is_none(),
            crate::language::Msg("server.ssh.another_admin")
        );
        ensure!(
            user.key && user.verified,
            user.login_reason
                .clone()
                .unwrap_or_else(|| Msg("server.ssh_policy.no_key").into())
        );
        ensure!(
            self.allows(user),
            crate::language::Msg("server.ssh.admin_blocked")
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
    let field = |key: &str| -> Result<&str> {
        let mut values = raw
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(k, _)| *k == key);
        let value = values
            .next()
            .ok_or(crate::language::Msg("server.ssh.incomplete"))?
            .1
            .trim();
        ensure!(
            values.next().is_none(),
            crate::language::Text {
                key: "server.checks.manual",
                args: serde_json::json!({"key": key.to_string()})
            }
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
        crate::language::Msg("server.ssh.methods")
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
            crate::language::Msg("server.ssh.hardware_check")
        );
    }
    let interactive = if factor == Some(Factor::Totp) {
        ensure!(
            field("usepam")? == "yes",
            crate::language::Msg("server.ssh.pam_code")
        );
        "yes"
    } else {
        "no"
    };
    ensure!(
        (field("kbdinteractiveauthentication")? == interactive
            || (key_only && field("kbdinteractiveauthentication")? == "yes"))
            && field("permitemptypasswords")? == "no",
        crate::language::Msg("server.ssh.manual_review")
    );
    let publickey = match field("pubkeyauthentication")? {
        "yes" => true,
        "no" if !key_only && factor.is_none() => false,
        _ => bail!(crate::language::Msg("server.ssh.check_methods")),
    };
    ensure!(
        field("strictmodes")? == "yes",
        crate::language::Msg("server.ssh.strict")
    );
    ensure!(
        field("authorizedkeyscommand")? == "none"
            && field("trustedusercakeys")? == "none"
            && field("forcecommand")? == "none"
            && field("chrootdirectory")? == "none",
        crate::language::Msg("server.ssh.unusual_sources")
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
        crate::language::Msg("server.ssh.authorized_files")
    );
    let root = match field("permitrootlogin")? {
        "without-password" | "prohibit-password" => "prohibit-password",
        value @ ("no" | "yes" | "forced-commands-only") => value,
        _ => bail!(crate::language::Msg("server.ssh.root_mode")),
    };
    let password = match field("passwordauthentication")? {
        "yes" => true,
        "no" => false,
        _ => bail!(crate::language::Msg("server.ssh.password_mode_unknown")),
    };
    let port = field("port")?.parse::<u16>()?;
    ensure!(port > 0, crate::language::Msg("server.ssh.port_missing"));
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
    restriction: &mut Option<Msg>,
    reused_group: Option<&str>,
) -> Result<bool> {
    let mut include = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with(MARK) || line.starts_with(MATCH) || line.starts_with("# End Arivo SSH")
        {
            bail!(crate::language::Msg("server.ssh.manual_markers"))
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
            crate::language::Msg("server.ssh.directive")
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
                    crate::language::Msg("server.ssh.include")
                );
                include = true;
            }
            "match" => {
                restriction.get_or_insert(Msg("server.ssh_policy.match"));
            }
            "allowusers" | "denyusers" | "allowgroups" | "denygroups" => {
                restriction.get_or_insert(Msg("server.ssh_policy.manual_lists"));
            }
            "authenticationmethods"
                if !matches!(value, "any" | "publickey" | "\"any\"" | "\"publickey\"") =>
            {
                restriction.get_or_insert(Msg("server.ssh_policy.authentication"));
            }
            "loglevel" if !matches!(value.to_ascii_lowercase().as_str(), "info" | "verbose") => {
                restriction.get_or_insert(Msg("server.ssh_policy.log_level"));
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
            ensure!(port > 0, crate::language::Msg("server.ssh.port_invalid"));
            lines.push(format!("Port {port}"));
        }
        if let Some(root) = &patch.root {
            ensure!(
                matches!(root.as_str(), "no" | "prohibit-password"),
                crate::language::Msg("server.ssh.root_choices")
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
            ensure!(!value, crate::language::Msg("server.ssh.key_rule"));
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
                crate::language::Msg("server.ssh.keep_sources")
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
                    crate::language::Msg("server.ssh.factor_conflict")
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
                    crate::language::Msg("server.ssh.exceptions")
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
        let owned: Self = serde_json::from_str(line)
            .map_err(|error| crate::language::Msg("server.ssh.block").because(error))?;
        let (prefix, suffix) = owned.parts()?;
        let base = text
            .strip_prefix(&prefix)
            .and_then(|s| s.strip_suffix(&suffix))
            .ok_or(crate::language::Msg("server.ssh.custom_block"))?;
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
            crate::language::Msg("server.ssh.config_size")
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
    ) -> Result<(String, Effective, Vec<Text>)> {
        ensure!(
            change
                .as_object()
                .is_some_and(|v| !v.is_empty() && v.values().all(|item| !item.is_null())),
            crate::language::Msg("server.ssh.only_changes")
        );
        let update: Changes = serde_json::from_value(change.clone())
            .map_err(|error| crate::language::Msg("server.ssh.values").because(error))?;
        let replace_requirement = update.key_only == Some(false)
            && current.settings.key_only
            && update.password == Some(true);
        ensure!(
            update.key_only.is_none() || replace_requirement,
            crate::language::Msg("server.ssh.remove_key_requirement")
        );
        ensure!(
            !current.settings.key_only
                || (update.password_users.is_none()
                    && (update.password.is_none() || replace_requirement)),
            crate::language::Msg("server.ssh.requires_key")
        );
        if update.publickey.is_some() {
            ensure!(
                change.as_object().is_some_and(|o| o.len() == 1),
                crate::language::Msg("server.ssh.change_key_only")
            );
        }
        let mut owned = self.clone();
        let mut next = current.clone();
        let new = &mut next.settings;
        let mut summary = Vec::new();
        if replace_requirement {
            new.key_only = false;
            owned.policy.key_only = Some(false);
            summary.push(Msg("server.ssh_policy.replace").into());
        }
        if let Some(value) = update.publickey
            && value != new.publickey
        {
            ensure!(
                new.password && !new.key_only,
                crate::language::Msg("server.ssh.password_first")
            );
            if !value {
                ensure!(
                    self.factors.is_empty(),
                    crate::language::Msg("server.ssh.need_mfa_key")
                );
                summary.push(Msg("server.ssh_policy.disable_keys").into());
            } else {
                summary.push(Msg("server.ssh_policy.enable_keys").into());
            }
            owned.policy.publickey = Some(value);
            new.publickey = value;
        }
        if let Some(enabled) = update.managed_keys {
            ensure!(new.publickey, crate::language::Msg("server.ssh.keys_first"));
            ensure!(enabled, crate::language::Msg("server.ssh.keep_file"));
            if !new.managed_keys {
                owned.paths = current.paths.clone();
                owned.policy.managed_keys = Some(true);
                next.paths.push(SOURCE.into());
                new.managed_keys = true;
                summary.push(Msg("server.ssh_policy.add_source").into());
            }
        }
        if let Some(value) = update.password
            && value != new.password
        {
            summary.push(
                Msg(if value {
                    "server.ssh_policy.password_yes"
                } else {
                    "server.ssh_policy.password_no"
                })
                .into(),
            );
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
                crate::language::Msg("server.ssh.root_force")
            );
            summary.push(
                if mode == "no" {
                    Msg("server.ssh_policy.disable_root")
                } else {
                    Msg("server.ssh_policy.root_keys")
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
            crate::language::Msg("server.ssh.root_choose")
        );
        ensure!(
            new.publickey || new.password,
            crate::language::Msg("server.ssh.keep_access")
        );
        if let Some(port) = update.port
            && port != new.port
        {
            ensure!(
                port == 22 || (port >= 1024 && !matches!(port, 8731..=8733 | 28731 | 28732)),
                crate::language::Msg("server.ssh.port_range")
            );
            summary.push(Text {
                key: "server.ssh_policy.port_change",
                args: json!({"old":new.port.to_string(),"port":port.to_string()}),
            });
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
                    let key = match entries.get(name) {
                        Some(true) => "server.ssh_policy.user_allow",
                        Some(false) => "server.ssh_policy.user_deny",
                        None => "server.ssh_policy.user_default",
                    };
                    summary.push(Text {
                        key,
                        args: json!({"name":name}),
                    });
                }
            }
            owned.policy.password_users = Some(entries.clone());
            new.password_users = entries;
        }
        for (label, requested, managed, active) in [
            (
                Msg("server.ssh_policy.allow_users"),
                update.allow_users,
                &mut owned.policy.allow_users,
                &mut new.allow_users,
            ),
            (
                Msg("server.ssh_policy.deny_users"),
                update.deny_users,
                &mut owned.policy.deny_users,
                &mut new.deny_users,
            ),
            (
                Msg("server.ssh_policy.allow_groups"),
                update.allow_groups,
                &mut owned.policy.allow_groups,
                &mut new.allow_groups,
            ),
            (
                Msg("server.ssh_policy.deny_groups"),
                update.deny_groups,
                &mut owned.policy.deny_groups,
                &mut new.deny_groups,
            ),
        ] {
            if let Some(list) = requested
                && list != *active
            {
                names(&list)?;
                access_list(label, &list, &mut summary);
                *managed = Some(list.clone());
                *active = list;
            }
        }
        ensure!(!summary.is_empty(), crate::language::Msg("server.ssh.same"));
        Ok((owned.render(base)?, next, summary))
    }
}
