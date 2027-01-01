//! Parse public account data. Never load shadow password hashes or private
//! keys. A nonstandard identity provider or an incomplete check disables writes.
use super::*;

const RESERVED: &[&str] = &[
    "root",
    "nobody",
    "daemon",
    "bin",
    "sys",
    "users",
    "admin",
    "adm",
    "sudo",
    "wheel",
    "docker",
    "dockerroot",
    "lxd",
    "lxc",
    "incus",
    "podman",
    "containerd",
    "disk",
    "shadow",
    "ssh",
    "sshd",
    "systemd-journal",
    "backup",
    "kvm",
    "libvirt",
    "ubuntu",
    "debian",
    "operator",
    "www-data",
    "postgres",
    "mysql",
];
const SERVICE_PREFIX: &str = "arivo";

pub(super) fn allowed(name: &str) -> bool {
    (1..=31).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_-".contains(&c))
        && !name.starts_with(SERVICE_PREFIX)
        && !RESERVED.contains(&name)
}

fn load_text(path: &Path) -> Result<String> {
    String::from_utf8(runtime::read_limited(path, 1024 * 1024)?)
        .map_err(|error| crate::language::Msg("server.ssh.encoding").because(error))
}

fn identities(passwd: &str, groups: &str) -> Result<Live> {
    let mut live = Live::default();
    for line in passwd.lines().filter(|l| !l.is_empty()) {
        let parts = line.split(':').collect::<Vec<_>>();
        let [name, _, uid, gid, label, home, shell] = parts.as_slice() else {
            bail!(crate::language::Msg("server.ssh.passwd_format"))
        };
        live.users.push(User {
            user: name.to_string(),
            uid: uid.parse()?,
            gid: gid.parse()?,
            label: label.to_string(),
            home: home.into(),
            shell: shell.to_string(),
        });
    }
    for line in groups.lines().filter(|l| !l.is_empty()) {
        let parts = line.split(':').collect::<Vec<_>>();
        let [name, _, gid, members] = parts.as_slice() else {
            bail!(crate::language::Msg("server.ssh.group_format"))
        };
        live.groups.push(Group {
            group: name.to_string(),
            gid: gid.parse()?,
            members: members
                .split(',')
                .filter(|m| !m.is_empty())
                .map(str::to_owned)
                .collect(),
        });
    }
    ensure!(
        live.users.iter().any(|u| u.uid == 0) && live.groups.iter().any(|g| g.gid == 0),
        crate::language::Msg("server.ssh.system_entries")
    );
    Ok(live)
}

fn bounds(raw: &str, kind: &str) -> Result<(u32, u32)> {
    let number = |key: String| -> Result<u32> {
        let mut lines = raw
            .lines()
            .map(str::split_ascii_whitespace)
            .filter(|parts| parts.clone().next() == Some(&key));
        let n = lines
            .next()
            .and_then(|mut p| p.nth(1))
            .ok_or(crate::language::Msg("server.ssh.ranges"))?;
        ensure!(
            lines.next().is_none(),
            crate::language::Msg("server.ssh.ambiguous")
        );
        Ok(n.parse()?)
    };
    let min = number(format!("{kind}_MIN"))?.max(20000);
    let max = number(format!("{kind}_MAX"))?.min(59999);
    ensure!(min <= max, crate::language::Msg("server.ssh.no_range"));
    Ok((min, max))
}

fn local_sources(nss: &str) -> bool {
    let mut sources = BTreeSet::new();
    for (db, providers) in nss
        .lines()
        .filter_map(|line| line.split('#').next()?.split_once(':'))
    {
        let db = db.trim();
        if matches!(
            db,
            "passwd" | "group" | "shadow" | "gshadow" | "sudoers" | "initgroups"
        ) {
            let providers = providers.split_ascii_whitespace().collect::<Vec<_>>();
            if !matches!(providers.as_slice(), ["files"] | ["files", "systemd"]) {
                return false;
            }
            sources.insert(db);
        }
    }
    sources.contains("passwd") && sources.contains("group")
}

fn privileged(raw: &str, names: &mut BTreeSet<String>) -> Result<()> {
    for line in raw.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with("@include") || line.starts_with("#include") {
            ensure!(
                matches!(
                    line.split_ascii_whitespace().collect::<Vec<_>>().as_slice(),
                    ["@includedir" | "#includedir", "/etc/sudoers.d"]
                ),
                crate::language::Msg("server.ssh.sudo_sources")
            );
            continue;
        }
        if line.starts_with('#') && !line.as_bytes().get(1).is_some_and(u8::is_ascii_digit) {
            continue;
        }
        let principal = line.split_ascii_whitespace().next().unwrap_or_default();
        ensure!(
            !principal.contains(['*', '?', '[', '+', ',', '\\'])
                && !matches!(principal, "ALL" | "User_Alias")
                && !line.ends_with('\\'),
            crate::language::Msg("server.ssh.sudo_rules")
        );
        for name in line
            .split(|c: char| !c.is_ascii_alphanumeric() && !"_-".contains(c))
            .filter(|n| !n.is_empty())
        {
            names.insert(name.to_ascii_lowercase());
        }
    }
    Ok(())
}

fn process_ids(status: &str, live: &mut Live) {
    for (kind, values) in status.lines().filter_map(|line| line.split_once(':')) {
        let ids = values
            .split_ascii_whitespace()
            .filter_map(|v| v.parse::<u32>().ok());
        match kind {
            "Uid" => live.busy_users.extend(ids),
            "Gid" | "Groups" => live.busy_groups.extend(ids),
            _ => {}
        }
    }
}

impl Live {
    fn safety(&mut self, reg: &Registry) -> Result<()> {
        ensure!(
            Path::new("/etc/debian_version").is_file()
                && [
                    SHELL,
                    NO_SHELL,
                    "/usr/sbin/useradd",
                    "/usr/sbin/usermod",
                    "/usr/sbin/userdel",
                    "/usr/sbin/groupadd",
                    "/usr/sbin/groupmod",
                    "/usr/sbin/groupdel",
                    "/usr/bin/gpasswd",
                    "/usr/bin/getent"
                ]
                .iter()
                .all(|p| Path::new(p).is_file()),
            crate::language::Msg("server.ssh.platform")
        );
        ensure!(
            local_sources(&load_text(Path::new("/etc/nsswitch.conf"))?),
            crate::language::Msg("server.ssh.directory")
        );
        let defaults = Path::new("/etc/default/useradd");
        if defaults.try_exists()? {
            ensure!(
                !load_text(defaults)?
                    .lines()
                    .filter_map(|s| s.split_once('='))
                    .any(|(key, value)| key.trim() == "GROUPS" && !value.trim().is_empty()),
                crate::language::Msg("server.ssh.useradd")
            );
        }
        let defs = load_text(Path::new("/etc/login.defs"))?;
        self.uid_bounds = bounds(&defs, "UID")?;
        self.gid_bounds = bounds(&defs, "GID")?;
        ensure!(
            !defs
                .lines()
                .any(|line| line.split_ascii_whitespace().next() == Some("USERDEL_CMD")),
            crate::language::Msg("server.ssh.userdel")
        );
        for path in [
            "/etc/shadow-maint/userdel-pre.d",
            "/etc/shadow-maint/userdel-post.d",
            "/etc/shadow-maint/useradd-pre.d",
            "/etc/shadow-maint/useradd-post.d",
        ] {
            ensure!(
                !Path::new(path).try_exists()? || fs::read_dir(path)?.next().is_none(),
                crate::language::Msg("server.ssh.handlers")
            );
        }
        let sudo = Path::new("/etc/sudoers");
        if sudo.try_exists()? {
            privileged(&load_text(sudo)?, &mut self.protected)?;
        }
        let extra = Path::new("/etc/sudoers.d");
        if extra.try_exists()? {
            for entry in fs::read_dir(extra)? {
                let p = entry?.path();
                privileged(&load_text(&p)?, &mut self.protected)?;
            }
        }
        let dir = Path::new(HOMES);
        if dir.try_exists()? {
            check_root(dir)?;
            for item in fs::read_dir(dir)? {
                let entry = item?;
                let name = entry.file_name().to_string_lossy().to_string();
                let meta = fs::symlink_metadata(entry.path())?;
                self.occupied.insert(name.clone());
                if meta.is_dir() && meta.mode() & 0o022 == 0 {
                    self.homes
                        .insert(name, (meta.uid(), meta.dev(), meta.ino()));
                }
            }
        }
        for u in reg.users.values() {
            let file = Path::new("/etc/ssh/arivo-keys").join(format!("{}-{}", u.user, u.uid));
            if file.try_exists()? {
                let m = fs::symlink_metadata(file)?;
                if !m.is_file() || m.len() != 0 {
                    self.keys.insert(u.user.clone());
                }
            }
        }
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            if !entry
                .file_name()
                .as_encoded_bytes()
                .iter()
                .all(u8::is_ascii_digit)
            {
                continue;
            }
            match fs::read(entry.path().join("status")) {
                Ok(bytes) => process_ids(&String::from_utf8_lossy(&bytes), self),
                // Processes can exit between reading /proc and opening status.
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        || e.raw_os_error() == Some(libc::ESRCH) => {}
                Err(_) => bail!(crate::language::Msg("server.ssh.processes")),
            }
        }
        self.account_readiness()
    }

    fn account_readiness(&self) -> Result<()> {
        ensure!(
            self.sessions.is_some(),
            crate::language::Msg("server.ssh.sessions")
        );
        ensure!(
            !self.passwords.is_empty(),
            crate::language::Msg("server.ssh.passwords")
        );
        Ok(())
    }

    pub(super) async fn read(reg: &Registry) -> Result<Self> {
        let passwd = load_text(Path::new(USERS))?;
        let groups = load_text(Path::new(GROUPS))?;
        let mut live = identities(&passwd, &groups)?;
        let mut status = program("/usr/bin/passwd");
        status.args(["--status", "--all"]);
        // A complete directory check may involve a cold NSS service. Give
        // both reads the same bounded interval. Fail closed on either error.
        const READ_SECS: u64 = 10;
        let (sessions, states) = tokio::join!(
            crate::ssh_access::logged_in(READ_SECS),
            output(&mut status, READ_SECS, 1024 * 1024)
        );
        live.sessions = sessions;
        if let Ok(raw) = states {
            for line in String::from_utf8_lossy(&raw).lines() {
                let mut words = line.split_ascii_whitespace();
                if let (Some(name), Some(state @ ("L" | "NP" | "P"))) = (words.next(), words.next())
                {
                    live.passwords.insert(name.into(), state.into());
                }
            }
        }
        if let Err(e) = live.safety(reg) {
            live.unavailable = Some(crate::problem::detail(&e));
        }
        let host = fs::read_to_string("/etc/machine-id").unwrap_or_default();
        live.stamp = digest(serde_json::to_vec(&(
            host,
            &live.users,
            &live.groups,
            &live.passwords,
            &live.protected,
            live.uid_bounds,
            live.gid_bounds,
        ))?);
        Ok(live)
    }
}

impl Live {
    pub(super) fn check_name(&self, name: &str, id: u32) -> Result<()> {
        ensure!(
            allowed(name)
                && !self.protected.contains(name)
                && !self.protected.contains(&id.to_string()),
            crate::problem::LINUX_NAME.localized(BLOCKED)
        );
        Ok(())
    }
    pub(super) fn group<'a>(&'a self, reg: &Registry, name: &str) -> Result<&'a Group> {
        let row = self
            .groups
            .iter()
            .find(|g| g.group == name)
            .ok_or(crate::language::Msg("server.ssh.group_missing"))?;
        self.check_name(name, row.gid)?;
        let expected = reg.groups.get(name).ok_or(UNMANAGED)?;
        ensure!(
            row == expected
                && (20000..60000).contains(&row.gid)
                && self
                    .groups
                    .iter()
                    .filter(|g| g.group == name || g.gid == row.gid)
                    .count()
                    == 1
                && self
                    .users
                    .iter()
                    .filter(|u| u.gid == row.gid)
                    .all(|u| reg.users.get(&u.user) == Some(u))
                && row.members.iter().all(|n| reg.users.contains_key(n)),
            DRIFT
        );
        Ok(row)
    }
    pub(super) fn managed_user<'a>(&'a self, reg: &Registry, name: &str) -> Result<&'a User> {
        let row = self
            .users
            .iter()
            .find(|u| u.user == name)
            .ok_or(crate::language::Msg("server.ssh.user_missing"))?;
        self.check_name(name, row.uid)?;
        let expected = reg.users.get(name).ok_or(UNMANAGED)?;
        ensure!(!self.groups.iter().any(|g| g.group == name), DRIFT);
        ensure!(
            row == expected
                && (20000..60000).contains(&row.uid)
                && row.home == home(name)
                && self
                    .users
                    .iter()
                    .filter(|u| u.user == name || u.uid == row.uid)
                    .count()
                    == 1
                && self.passwords.get(name).is_some_and(|p| {
                    p == if reg.password_set.contains(name) {
                        "P"
                    } else {
                        "L"
                    }
                })
                && self.homes.get(name).is_some_and(|h| h.0 == row.uid),
            DRIFT
        );
        let primary = self.groups.iter().find(|g| g.gid == row.gid).ok_or(DRIFT)?;
        self.group(reg, &primary.group)?;
        for g in self.groups.iter().filter(|g| g.members.contains(name)) {
            self.group(reg, &g.group)
                .map_err(|error| check_failure(error, DRIFT))?;
        }
        ensure!(
            reg.groups
                .values()
                .filter(|g| g.members.contains(name))
                .all(|g| self.groups.contains(g)),
            DRIFT
        );
        Ok(row)
    }
    pub(super) fn user<'a>(&'a self, reg: &Registry, name: &str) -> Result<&'a User> {
        let row = self.managed_user(reg, name)?;
        ensure!(
            !self.busy_users.contains(&row.uid)
                && !self.sessions.iter().flatten().any(|v| v["user"] == name),
            crate::language::Msg("server.ssh.user_active")
        );
        ensure!(
            !self.keys.contains(name),
            crate::language::Msg("server.ssh.revoke_first")
        );
        Ok(row)
    }
    pub(super) fn unused(&self, g: &Group) -> Result<()> {
        ensure!(
            g.members.is_empty() && !self.users.iter().any(|u| u.gid == g.gid),
            crate::language::Msg("server.ssh.group_used")
        );
        ensure!(
            !self.busy_groups.contains(&g.gid),
            crate::language::Msg("server.ssh.group_busy")
        );
        Ok(())
    }

    pub(super) fn list(&self, reg: &Registry) -> Value {
        // Part of the inventory can be large on shared hosts. Response
        // truncation never affects the broker's eligibility checks.
        let mut users = Vec::new();
        let mut groups = Vec::new();
        let mut partial = false;
        let mut left = 700_000_usize;
        let mut user_rows = self.users.iter().collect::<Vec<_>>();
        let mut group_rows = self.groups.iter().collect::<Vec<_>>();
        user_rows.sort_by_key(|u| {
            (
                !reg.users.contains_key(&u.user),
                !(1000..60000).contains(&u.uid),
                &u.user,
            )
        });
        group_rows.sort_by_key(|g| {
            (
                !reg.groups.contains_key(&g.group),
                !(1000..60000).contains(&g.gid),
                &g.group,
            )
        });
        for row in user_rows {
            let managed = reg.users.contains_key(&row.user);
            let reason = self
                .user(reg, &row.user)
                .err()
                .map(|e| crate::problem::detail(&e));
            let primary = self
                .groups
                .iter()
                .find(|g| g.gid == row.gid)
                .map(|g| &g.group);
            let other = self
                .groups
                .iter()
                .filter(|g| g.members.contains(&row.user))
                .map(|g| &g.group)
                .collect::<Vec<_>>();
            let login = !matches!(
                row.shell.rsplit('/').next().unwrap_or_default(),
                "nologin" | "false" | "sync" | "shutdown" | "halt" | ""
            );
            let item = json!({"user":row.user,"uid":row.uid,"gid":row.gid,"shell":row.shell,"login":login,
                "password_state":self.passwords.get(&row.user),"primary":primary,"groups":other,
                "label":reg.users.get(&row.user).map(|u|&u.label),
                "managed":managed,"reason":reason.as_ref().map(Text::english),"labels":{"reason":reason},"writable":reason.is_none()&&self.unavailable.is_none()});
            let size = item.to_string().len() + 1;
            if size > left.saturating_sub(240_000) {
                partial = true;
                break;
            }
            left -= size;
            users.push(item);
        }
        for g in group_rows {
            let managed = reg.groups.contains_key(&g.group);
            let reason = self
                .group(reg, &g.group)
                .err()
                .map(|e| crate::problem::detail(&e));
            let busy = self.unused(g).err().map(|e| crate::problem::detail(&e));
            let primary = self
                .users
                .iter()
                .filter(|u| u.gid == g.gid)
                .map(|u| &u.user)
                .collect::<Vec<_>>();
            let item = json!({"group":g.group,"gid":g.gid,"primary":primary,"members":g.members,
                "managed":managed,"writable":reason.is_none()&&self.unavailable.is_none(),"reason":reason.as_ref().map(Text::english),"busy":busy.as_ref().map(Text::english),"labels":{"reason":reason,"busy":busy}});
            let size = item.to_string().len() + 1;
            if size > left {
                partial = true;
                break;
            }
            left -= size;
            groups.push(item);
        }
        json!({"users":users,"groups":groups,"sessions":self.sessions,"partial":partial,
               "reserved_names":RESERVED,"reserved_prefix":SERVICE_PREFIX,
               "available":self.unavailable.is_none(),"reason":self.unavailable.as_ref().map(Text::english).unwrap_or_default(),"labels":{"reason":self.unavailable},"homes":HOMES})
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::linux_accounts::plan::Request;

    const PASSWD: &str = "root:x:0:0:root:/root:/bin/bash\nexisting:x:1001:1001:Private field:/home/existing:/bin/bash\nlena:x:20000:20000:Example:/var/lib/arivo-users/lena:/bin/bash\n";
    const GROUP: &str =
        "root:x:0:\nexisting:x:1001:\ndocker:x:998:\ndev:x:20000:\ntesters:x:20001:\n";
    #[test]
    fn postcondition_wrappers_preserve_the_original_linux_hint_and_hide_private_causes()
    -> Result<()> {
        let (live, reg) = setup()?;
        let failure = live.group(&reg, "root").err().unwrap();
        assert_eq!(crate::problem::code(&failure), "linux_name");
        let wrapped = check_failure(failure, DRIFT);
        assert_eq!(crate::problem::code(&wrapped), "linux_name");
        let packet = crate::problem::executor_reply(&wrapped);
        assert_eq!(packet["error"], DRIFT.english());
        assert_eq!(packet["code"], "linux_name");
        let generic = check_failure(anyhow::anyhow!("private-fixture"), DRIFT);
        let packet = crate::problem::executor_reply(&generic);
        assert_eq!(packet["presentation"]["key"], DRIFT.0);
        assert!(!packet.to_string().contains("private-fixture"));
        Ok(())
    }

    #[tokio::test]
    async fn locale_never_changes_a_reviewed_linux_action_or_target() -> Result<()> {
        let (live, reg) = setup()?;
        let ts = now();
        for (request, markers) in [
            (
                json!({"action":"group-create","name":"group1"}),
                ["Create group", "Создать группу", "Gruppe"],
            ),
            (
                json!({"action":"group-rename","name":"testers","next_name":"group2"}),
                ["Rename group", "Переименовать группу", "umbenennen"],
            ),
            (
                json!({"action":"group-delete","name":"testers"}),
                ["Delete group", "Удалить группу", "löschen"],
            ),
            (
                json!({"action":"user-create","name":"alex","group":"dev","login":true}),
                ["Create user", "Создать пользователя", "erstellen"],
            ),
            (
                json!({"action":"user-edit","name":"lena","login":false,"label":"Übersicht Ж"}),
                ["Edit user", "Изменить пользователя", "bearbeiten"],
            ),
            (
                json!({"action":"join","name":"lena","group":"testers"}),
                ["Add", "Добавить в группу", "hinzufügen"],
            ),
            (
                json!({"action":"user-delete","name":"lena"}),
                ["Delete user", "Удалить пользователя", "löschen"],
            ),
        ] {
            let mut input = request;
            input["prepared"] = json!(ts);
            let request: Request = serde_json::from_value(input)?;
            let prepared = live.plan(&reg, &request)?;
            let before = prepared.review(&reg, &live, &request)?;
            for (tag, marker) in ["en", "ru", "de"].into_iter().zip(markers) {
                crate::language::resolve("panel",tag).scope(async {
                    let mut view=live.plan(&reg,&request)?.review(&reg,&live,&request)?;
                    assert_eq!(view,before);
                    crate::ssh_admin::present("linux-account-plan",&mut view);
                    let summary=field(&view,"summary");
                    assert!(summary.contains(marker) && summary.contains(field(&before,"name")),"{summary}");
                    assert!(summary.contains(&before["number"].to_string()));
                    assert!(!field(&view,"notice").contains("L-"));
                    for key in ["plan","prepared","name","object","number","operation","label","previous_gid"] {
                        assert_eq!(before[key],view[key],"{key}");
                    }
                    let data=json!({"confirm":true,"confirm_name":view["name"],"prepared":ts,"plan":view["plan"]});
                    confirm(field(&view,"operation"),&data,&before)?;
                    Ok::<_,anyhow::Error>(())
                }).await?;
            }
        }
        Ok(())
    }

    pub(in crate::linux_accounts) fn setup() -> Result<(Live, Registry)> {
        let mut live = identities(PASSWD, GROUP)?;
        let mut reg = Registry::default();
        for row in &live.groups[3..] {
            reg.groups.insert(row.group.clone(), row.clone());
            reg.names.insert(row.group.clone());
        }
        reg.users.insert("lena".into(), live.users[2].clone());
        reg.names.insert("lena".into());
        reg.last_uid = 20000;
        reg.last_gid = 20001;
        live.homes.insert("lena".into(), (20000, 2, 1234));
        live.sessions = Some(Vec::new());
        live.passwords.insert("lena".into(), "L".into());
        live.uid_bounds = (20000, 59999);
        live.gid_bounds = (20000, 59999);
        Ok((live, reg))
    }

    #[test]
    fn incomplete_account_inventory_identifies_the_missing_check_and_stops_changes() -> Result<()> {
        let (mut live, reg) = setup()?;
        let req: Request =
            serde_json::from_value(json!({"action":"group-create","name":"readiness"}))?;
        live.account_readiness()?;
        live.sessions = None;
        live.unavailable = Some(crate::problem::detail(
            &live.account_readiness().unwrap_err(),
        ));
        assert!(
            live.unavailable.as_ref().unwrap().english().contains("who")
                && live.plan(&reg, &req).is_err()
        );
        live.sessions = Some(Vec::new());
        live.passwords.clear();
        live.unavailable = Some(crate::problem::detail(
            &live.account_readiness().unwrap_err(),
        ));
        assert!(
            live.unavailable
                .as_ref()
                .unwrap()
                .english()
                .contains("passwd --status")
                && live.plan(&reg, &req).is_err()
        );
        Ok(())
    }

    #[test]
    fn only_a_verified_deleted_group_can_get_a_fresh_gid_after_separate_consent() -> Result<()> {
        let (before, reg) = setup()?;
        let delete: Request =
            serde_json::from_value(json!({"action":"group-delete","name":"testers"}))?;
        let change = before.plan(&reg, &delete)?;
        let mut after = setup()?.0;
        after.groups.retain(|row| row.group != "testers");
        change.verify(&before, &after, &delete)?;
        let deleted = change.desired;
        let create: Request =
            serde_json::from_value(json!({"action":"group-create","name":"testers"}))?;
        assert!(after.plan(&reg.reservation(&deleted), &create).is_err());
        let mut legacy = serde_json::to_value(&deleted)?;
        legacy.as_object_mut().unwrap().remove("removed_groups");
        let old: Registry = serde_json::from_value(legacy)?;
        let Err(error) = after.plan(&old, &create) else {
            panic!("reused an untyped historical name")
        };
        assert!(error.to_string().contains("does not confirm"));
        assert_eq!(crate::problem::code(&error), "linux_name_taken");
        let body = crate::problem::executor_reply(&error);
        assert_eq!(body["presentation"]["key"], "server.ssh.name_reserved");
        let mut bad = deleted.clone();
        bad.removed_groups.insert("testers".into(), 0);
        assert!(after.plan(&bad, &create).is_err());
        bad.removed_groups.insert("testers".into(), 20002);
        assert!(after.plan(&bad, &create).is_err());
        let new = after.plan(&deleted, &create)?;
        let reservation = deleted.reservation(&new.desired);
        assert!(reservation.removed_groups.is_empty() && reservation.names.contains("testers"));
        assert_eq!(reservation.last_gid, 20002);
        assert!(after.plan(&reservation, &create).is_err());
        let preview = new.review(&deleted, &after, &create)?;
        assert_eq!(preview["previous_gid"], 20001);
        assert_eq!(preview["number"], 20002);
        assert!(preview["notice"].as_str().unwrap().contains("group name"));
        for (tag, summary, impact) in [
            ("en", "Recreate group testers", "group name"),
            ("ru", "Создать группу testers заново", "имени группы"),
            ("de", "Gruppe testers neu erstellen", "Gruppennamen"),
        ] {
            let language = crate::language::resolve("panel", tag);
            let name = Text::from_server(&preview["labels"]["summary"])
                .unwrap()
                .render(language);
            assert!(
                name.contains(summary) && name.contains("20001") && name.contains("20002"),
                "{name}"
            );
            let warning = Text::from_server(&preview["labels"]["notice"])
                .unwrap()
                .render(language);
            assert!(warning.contains(impact), "{warning}");
        }
        assert_eq!(new.args, ["--gid", "20002", "--", "testers"]);
        assert!(new.desired.groups["testers"].members.is_empty());
        let mut input =
            json!({"confirm":true,"prepared":preview["prepared"],"plan":preview["plan"]});
        assert!(confirm("linux-account-apply", &input, &preview).is_err());
        input["confirm_name"] = json!("wrong");
        assert!(confirm("linux-account-apply", &input, &preview).is_err());
        input["confirm_name"] = json!("testers");
        confirm("linux-account-apply", &input, &preview)?;
        let mut reused = setup()?.0;
        reused.groups.last_mut().unwrap().gid = 20002;
        new.verify(&after, &reused, &create)?;
        let removed_again = reused.plan(&new.desired, &delete)?;
        removed_again.verify(&reused, &after, &delete)?;
        let next = after.plan(&removed_again.desired, &create)?;
        let reviewed_again = next.review(&removed_again.desired, &after, &create)?;
        assert_eq!(reviewed_again["previous_gid"], 20002);
        assert_eq!(reviewed_again["number"], 20003);
        assert!(confirm("linux-account-apply", &input, &reviewed_again).is_err());
        let renamed = before.plan(
            &reg,
            &serde_json::from_value(
                json!({"action":"group-rename","name":"testers","next_name":"newteam"}),
            )?,
        )?;
        assert!(after.plan(&renamed.desired, &create).is_err());
        assert!(
            after
                .plan(
                    &deleted,
                    &serde_json::from_value(
                        json!({"action":"group-rename","name":"dev","next_name":"testers"})
                    )?
                )
                .is_err()
        );
        assert!(
            after
                .plan(
                    &deleted,
                    &serde_json::from_value(
                        json!({"action":"user-create","name":"testers","group":"dev","login":true})
                    )?
                )
                .is_err()
        );
        assert!(before.plan(&deleted, &create).is_err());
        after.busy_groups.insert(20001);
        assert!(after.plan(&deleted, &create).is_err());
        after.busy_groups.clear();
        after.protected.insert("testers".into());
        assert!(after.plan(&deleted, &create).is_err());
        after.protected.clear();
        after.protected.insert("20001".into());
        assert!(after.plan(&deleted, &create).is_err());
        after.protected.clear();
        after.groups[0].members.insert("testers".into());
        assert!(after.plan(&deleted, &create).is_err());
        after.groups[0].members.clear();
        after.occupied.insert("testers".into());
        assert!(after.plan(&deleted, &create).is_err());
        after.occupied.clear();
        after.users[1].gid = 20001;
        assert!(after.plan(&deleted, &create).is_err());
        Ok(())
    }

    #[test]
    fn protected_identity_sources_and_catalogue_redaction() -> Result<()> {
        assert!(local_sources(
            "passwd: files systemd\ngroup: files\nshadow: files systemd\n"
        ));
        assert!(!local_sources("passwd: files systemd\ngroup: files ldap\n"));
        assert!(!local_sources("passwd: compat\ngroup: files"));
        assert_eq!(
            bounds("UID_MIN 1000\nUID_MAX 60000", "UID")?,
            (20000, 59999)
        );
        assert!(bounds("UID_MIN 1000\nUID_MIN 1001\nUID_MAX 60000", "UID").is_err());
        assert!(identities(PASSWD, "malformed").is_err());
        assert!(identities("malformed", GROUP).is_err());
        let (mut live, reg) = setup()?;
        let data = live.list(&reg);
        assert!(data["available"] == true && data["users"][0]["writable"] == true);
        assert!(!data.to_string().contains("Private field"));
        assert!(live.user(&reg, "root").is_err());
        assert!(live.user(&reg, "existing").is_err());
        assert!(live.group(&reg, "docker").is_err());
        assert!(live.group(&reg, "existing").is_err());
        for name in [
            "admin",
            "arivo-service",
            "sudo",
            "-x",
            "user:foo",
            "../file",
            "wheel",
            "docker",
            "arivo",
            "0",
            "UPPER",
        ] {
            assert!(!allowed(name));
        }
        let mut protected = BTreeSet::new();
        privileged(
            "root ALL=(ALL) ALL\n%sudo ALL=(ALL) ALL\nlena ALL=(root) /bin/true\n@includedir /etc/sudoers.d",
            &mut protected,
        )?;
        assert!(privileged("#include /custom", &mut protected).is_err());
        assert!(privileged("ALL ALL=(ALL) ALL", &mut protected).is_err());
        live.protected = protected;
        assert!(live.user(&reg, "lena").is_err());
        live.protected.clear();
        process_ids(
            "Name:\tworker\nUid:\t1 20000 1 1\nGid:\t0 20002 2 3\nGroups:\t20001\n",
            &mut live,
        );
        assert!(live.user(&reg, "lena").is_err());
        assert!(live.unused(&live.groups[4]).is_err());
        Ok(())
    }

    #[test]
    fn users_and_groups_require_whole_current_owner_membership_and_home() -> Result<()> {
        let (mut live, reg) = setup()?;
        let request: Request =
            serde_json::from_value(json!({"action":"user-delete","name":"lena"}))?;
        let change = live.plan(&reg, &request)?;
        assert_eq!(change.binary, "/usr/sbin/userdel");
        assert_eq!(change.args, ["--", "lena"]);
        let review = change.review(&reg, &live, &request)?;
        let mut apply = json!({"confirm":true,"confirm_name":"lena","prepared":review["prepared"],"plan":review["plan"]});
        confirm("linux-account-delete", &apply, &review)?;
        assert!(confirm("linux-account-apply", &apply, &review).is_err());
        apply["confirm_name"] = json!("existing");
        assert!(confirm("linux-account-delete", &apply, &review).is_err());
        let mut after = setup()?.0;
        assert!(change.verify(&live, &after, &request).is_err());
        after.users.pop();
        change.verify(&live, &after, &request)?;
        after.homes.clear();
        assert!(change.verify(&live, &after, &request).is_err());
        live.keys.insert("lena".into());
        assert!(live.plan(&reg, &request).is_err());
        live.keys.clear();
        live.sessions = Some(vec![json!({"user":"lena"})]);
        assert!(live.plan(&reg, &request).is_err());
        live.sessions = Some(vec![]);
        live.groups[2].members.insert("lena".into());
        assert!(live.plan(&reg, &request).is_err());
        live.groups[2].members.clear();
        live.passwords.insert("lena".into(), "P".into());
        assert!(live.plan(&reg, &request).is_err());
        live.passwords.insert("lena".into(), "L".into());
        live.users[1].uid = 20000;
        assert!(live.plan(&reg, &request).is_err());
        live.users[1].uid = 1001;
        live.homes.insert("lena".into(), (20001, 2, 1234));
        assert!(live.plan(&reg, &request).is_err());
        Ok(())
    }

    #[test]
    fn validated_input_no_arbitrary_ids_or_files_and_fresh_plan() -> Result<()> {
        let (mut live, reg) = setup()?;
        for json in [
            json!({"action":"user-create","name":"alice","password":"ignored"}),
            json!({"action":"user-create","name":"alice","uid":0}),
            json!({"action":"user-edit","name":"lena","shell":"/bin/custom"}),
            json!({"action":"user-delete","name":"lena","remove":true}),
        ] {
            assert!(serde_json::from_value::<Request>(json).is_err());
        }
        for json in [
            json!({"action":"user-edit","name":"lena","login":true,"label":"malformed:description"}),
            json!({"action":"group-delete","name":"dev"}),
            json!({"action":"group-create","name":"root"}),
            json!({"action":"group-rename","name":"testers","next_name":"sudo"}),
            json!({"action":"join","name":"lena","group":"docker"}),
            json!({"action":"leave","name":"lena","group":"dev"}),
        ] {
            assert!(live.plan(&reg, &serde_json::from_value(json)?).is_err());
        }
        let request: Request = serde_json::from_value(
            json!({"action":"user-create","name":"alex","label":"Новое имя","login":false,"group":"dev"}),
        )?;
        let change = live.plan(&reg, &request)?;
        assert_eq!(change.binary, "/usr/sbin/useradd");
        assert!(change.args.contains(&NO_SHELL.to_owned()));
        assert!(
            change
                .args
                .contains(&"/var/lib/arivo-users/alex".to_owned())
        );
        assert!(!change.args.contains(&"--password".to_owned()));
        assert_eq!(change.desired.users["alex"].uid, 20001);
        let old = change.review(&reg, &live, &request)?;
        live.stamp = "replaced".into();
        assert_ne!(old["plan"], change.review(&reg, &live, &request)?["plan"]);
        let stale = serde_json::from_value(
            json!({"action":"user-create","name":"alex","label":"Новое имя","login":false,"group":"dev","prepared":now()-960}),
        )?;
        assert!(change.review(&reg, &live, &stale).is_err());
        live.occupied.insert("alex".into());
        assert!(live.plan(&reg, &request).is_err());
        let mut retired = reg.clone();
        retired.names.insert("oldname".into());
        retired.last_gid = 21111;
        assert!(
            live.plan(
                &retired,
                &serde_json::from_value(json!({"action":"group-create","name":"oldname"}))?
            )
            .is_err()
        );
        let add = live.plan(
            &retired,
            &serde_json::from_value(json!({"action":"group-create","name":"other"}))?,
        )?;
        assert_eq!(add.desired.groups["other"].gid, 21112);
        Ok(())
    }

    #[test]
    fn membership_changes_are_local_and_verified_before_success() -> Result<()> {
        let (live, reg) = setup()?;
        let join: Request =
            serde_json::from_value(json!({"action":"join","name":"lena","group":"testers"}))?;
        let add = live.plan(&reg, &join)?;
        assert_eq!(add.args, ["--add", "lena", "testers"]);
        let (mut after, _) = setup()?;
        assert!(add.verify(&live, &after, &join).is_err());
        after.groups[4].members.insert("lena".into());
        add.verify(&live, &after, &join)?;
        assert!(after.plan(&add.desired, &join).is_err());
        let leave: Request =
            serde_json::from_value(json!({"action":"leave","name":"lena","group":"testers"}))?;
        let remove = after.plan(&add.desired, &leave)?;
        assert_eq!(remove.args, ["--delete", "lena", "testers"]);
        remove.verify(&after, &live, &leave)?;
        let edit: Request = serde_json::from_value(
            json!({"action":"user-edit","name":"lena","login":false,"label":"New"}),
        )?;
        let change = live.plan(&reg, &edit)?;
        assert_eq!(change.binary, "/usr/sbin/usermod");
        assert!(
            !change
                .args
                .iter()
                .any(|a| matches!(a.as_str(), "--uid" | "--gid" | "--move-home"))
        );
        let rename: Request = serde_json::from_value(
            json!({"action":"group-rename","name":"testers","next_name":"adminsqa"}),
        )?;
        let change = live.plan(&reg, &rename)?;
        assert_eq!(change.desired.groups["adminsqa"].gid, 20001);
        assert!(!change.desired.groups.contains_key("testers"));
        Ok(())
    }
}
