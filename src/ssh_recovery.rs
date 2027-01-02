//! A fallback must be usable independently of the managed key or session.
//! The directory offers cheap local hints. Only an effective per-user check
//! with current group membership and a distinct authorized key can approve it.
use super::*;
use std::collections::BTreeMap;

fn values<'a>(raw: &'a str, name: &str) -> Vec<&'a str> {
    raw.lines()
        .filter_map(|line| crate::ssh_config::directive(line, name))
        .flat_map(str::split_ascii_whitespace)
        .collect()
}

pub(super) fn criteria(raw: &str, user: Option<&User>) -> Result<String> {
    let listeners = values(raw, "listenaddress");
    let ports = if listeners.is_empty() {
        values(raw, "port")
    } else {
        listeners
            .into_iter()
            .map(|addr| addr.rsplit_once(':').map_or("", |v| v.1))
            .collect()
    };
    let unique = ports
        .into_iter()
        .map(str::parse::<u16>)
        .collect::<Result<BTreeSet<_>, _>>()?;
    let port = unique
        .first()
        .ok_or(crate::language::Msg("server.ssh.openssh_port"))?;
    ensure!(
        unique.len() == 1 && *port != 0,
        crate::language::Msg("server.ssh.ambiguous_port")
    );
    let Some(user) = user else {
        return Ok(format!("lport={port}"));
    };
    Ok(format!(
        "user={},host=localhost,addr=127.0.0.1,laddr=127.0.0.1,lport={port}",
        user.user
    ))
}

#[derive(Clone, Default)]
pub(super) struct Rules {
    key_only: bool,
    root: bool,
    algorithms: BTreeSet<String>,
    allow_users: BTreeSet<String>,
    deny_users: BTreeSet<String>,
    allow_groups: BTreeSet<String>,
    deny_groups: BTreeSet<String>,
}

impl Rules {
    pub(super) fn parse(raw: &str) -> Self {
        let names = |key| {
            values(raw, key)
                .into_iter()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        };
        let allow_users = names("allowusers");
        let deny_users = names("denyusers");
        let allow_groups = names("allowgroups");
        let deny_groups = names("denygroups");
        // Wildcards and user@host patterns cannot be proven from a panel
        // request. Never treat a partial match as proof of backup access.
        let literal = [&allow_users, &deny_users, &allow_groups, &deny_groups]
            .into_iter()
            .flatten()
            .all(|v| valid_login(v));
        let methods = values(raw, "authenticationmethods");
        Self {
            key_only: literal
                && values(raw, "pubkeyauthentication") == ["yes"]
                && (methods.is_empty()
                    || methods.contains(&"any")
                    || methods.contains(&"publickey"))
                && [
                    "forcecommand",
                    "chrootdirectory",
                    "pubkeyauthoptions",
                    "revokedkeys",
                ]
                .iter()
                .all(|key| values(raw, key).iter().all(|v| *v == "none"))
                && !values(raw, "permittty").contains(&"no"),
            root: matches!(
                values(raw, "permitrootlogin").as_slice(),
                ["yes" | "without-password" | "prohibit-password"]
            ),
            algorithms: values(raw, "pubkeyacceptedalgorithms")
                .into_iter()
                .flat_map(|s| s.split(','))
                .map(str::to_owned)
                .collect(),
            allow_users,
            deny_users,
            allow_groups,
            deny_groups,
        }
    }

    pub(super) fn accepts(&self, algorithm: &str) -> bool {
        self.key_only
            && (self.algorithms.contains(algorithm)
                || algorithm == "ssh-rsa"
                    && (self.algorithms.contains("rsa-sha2-256")
                        || self.algorithms.contains("rsa-sha2-512")))
    }

    fn allows(&self, user: &User, member: impl Fn(&String) -> bool) -> bool {
        self.key_only
            && user.login
            && (user.eligible() || user.user == "root" && user.uid == 0 && self.root)
            && (self.allow_users.is_empty() || self.allow_users.contains(&user.user))
            && !self.deny_users.contains(&user.user)
            && (self.allow_groups.is_empty() || self.allow_groups.iter().any(&member))
            && !self.deny_groups.iter().any(member)
    }

    pub(super) fn uses_groups(&self) -> bool {
        !self.allow_groups.is_empty() || !self.deny_groups.is_empty()
    }

    pub(super) fn candidates<'a>(&self, users: &'a [User], raw: Option<&str>) -> BTreeSet<&'a str> {
        let mut groups = BTreeMap::new();
        if self.uses_groups() {
            let Some(entries) = raw else {
                return BTreeSet::new();
            };
            for line in entries.lines() {
                let mut parts = line.split(':');
                let Some(name) = parts.next() else { continue };
                if !self.allow_groups.contains(name) && !self.deny_groups.contains(name) {
                    continue;
                }
                let Some(gid) = parts.nth(1).and_then(|gid| gid.parse::<u32>().ok()) else {
                    return BTreeSet::new();
                };
                let members = parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .collect::<BTreeSet<_>>();
                if groups.insert(name, (gid, members)).is_some() {
                    return BTreeSet::new();
                }
            }
        }
        users
            .iter()
            .take(2048)
            .filter(|user| {
                self.allows(user, |name| {
                    groups.get(name.as_str()).is_some_and(|(gid, members)| {
                        user.gid == *gid || members.contains(user.user.as_str())
                    })
                })
            })
            .map(|u| u.user.as_str())
            .collect()
    }

    pub(super) fn check(&self, user: &User, raw: &[u8]) -> Result<()> {
        let groups = std::str::from_utf8(raw)?
            .split_terminator('\0')
            .collect::<BTreeSet<_>>();
        ensure!(
            (!self.uses_groups() || !groups.is_empty() && raw.last() == Some(&0))
                && self.allows(user, |name| groups.contains(name.as_str())),
            crate::language::Msg("server.ssh.recovery_policy")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_key;
    use super::*;
    const USERS: &str = "root:x:0:0::/root:/bin/bash\nanna:x:1080:1212::/home/anna:/bin/bash\nsam:x:1091:1133::/home/sam:/bin/bash\nno:x:1100:1212::/home/no:/bin/false\n";
    const GROUPS: &str = "root:x:0:\nadmin:x:1212:\neditors:x:1133:sam\nops:x:484:anna,sam\n";
    const KEY: &str = "pubkeyauthentication yes\npubkeyacceptedalgorithms ssh-ed25519,rsa-sha2-512\nauthorizedkeysfile .ssh/authorized_keys /etc/ssh/arivo-keys/%u-%U\n";

    #[test]
    fn recovery_uses_one_effective_listener_and_rejects_ambiguous_contexts() -> Result<()> {
        let list = users(USERS);
        let user = Some(find(&list, "anna")?);
        let expected = "user=anna,host=localhost,addr=127.0.0.1,laddr=127.0.0.1,lport=2322";
        assert_eq!(criteria("port 2322", user)?, expected);
        assert_eq!(criteria("port 2322", None)?, "lport=2322");
        assert_eq!(
            criteria("Port 22\nListenAddress [::]:2322", user)?,
            expected
        );
        assert!(criteria("port 22\nPort 2222", user).is_err());
        assert_eq!(
            criteria(
                "port 22\nlistenaddress 127.0.0.1:2322\nlistenaddress [::]:2322",
                user
            )?,
            expected
        );
        for invalid in [
            "",
            "port 0",
            "port 22\nport 2222",
            "port 22\nlistenaddress broken",
            "listenaddress [::]:2222\nlistenaddress 127.0.0.1:22",
        ] {
            assert!(criteria(invalid, user).is_err());
        }
        Ok(())
    }

    #[test]
    fn backup_login_checks_exact_user_groups_and_an_independent_method() -> Result<()> {
        let list = users(USERS);
        let u = find(&list, "anna")?;
        let root = find(&list, "root")?;
        let group_rules = Rules::parse(&format!(
            "{KEY}allowusers anna\nallowusers sam\nallowgroups admin ops\ndenygroups editors\nauthenticationmethods any"
        ));
        assert_eq!(
            group_rules.candidates(&list, Some(GROUPS)),
            BTreeSet::from(["anna"])
        );
        assert!(group_rules.candidates(&list, None).is_empty());
        assert!(
            group_rules
                .candidates(&list, Some("ops:x:no:anna"))
                .is_empty()
        );
        assert!(
            group_rules
                .candidates(&list, Some("ops:x:1:anna\nops:x:2:sam"))
                .is_empty()
        );
        group_rules.check(u, b"admin\0")?;
        group_rules.check(u, b"staff\0ops\0")?;
        for bad in [b"".as_slice(), b"admin", b"admin\0editors\0", b"other\0"] {
            assert!(group_rules.check(u, bad).is_err());
        }
        assert!(group_rules.check(find(&list, "no")?, b"admin\0").is_err());
        for rule in [
            "denyusers anna",
            "allowusers someone",
            "allowusers anna@host",
            "denyusers adm*",
            "denygroups admin",
            "allowgroups staff",
            "forcecommand internal-sftp",
            "chrootdirectory /restricted",
            "authenticationmethods publickey,password",
            "authenticationmethods publickey,keyboard-interactive:pam",
            "pubkeyauthoptions verify-required",
            "revokedkeys /etc/ssh/revoked_keys",
            "permittty no",
        ] {
            let rules = Rules::parse(&format!("{KEY}{rule}"));
            assert!(rules.check(u, b"admin\0").is_err(), "{rule}");
            assert!(
                !rules.candidates(&list, Some(GROUPS)).contains("anna"),
                "{rule}"
            );
        }
        let normal = Rules::parse(&format!("{KEY}permitrootlogin forced-commands-only"));
        assert!(normal.check(root, b"").is_err());
        assert!(normal.accepts("ssh-ed25519") && normal.accepts("ssh-rsa"));
        assert!(!normal.accepts("ecdsa-sha2-nistp384"));
        Rules::parse(&format!("{KEY}permitrootlogin prohibit-password")).check(root, b"")?;
        Ok(())
    }

    #[tokio::test]
    async fn a_disabled_login_is_not_a_backup_but_its_grants_can_be_revoked() -> Result<()> {
        let list = users(USERS);
        let target = find(&list, "anna")?;
        let fallback = find(&list, "sam")?;
        let disabled = Policy::from_effective(
            &KEY.replace("authentication yes", "authentication no"),
            Some(target),
            (9, 1),
        );
        let effective = format!("{KEY}port 2022\ndenyusers anna");
        let allowed = Policy::from_effective(&effective, Some(fallback), (9, 1));
        assert!(!disabled.managed && disabled.revocable);
        assert!(disabled.recovery.check(target, b"").is_err());
        assert!(allowed.recovery.check(target, b"").is_err());
        allowed.recovery.check(fallback, b"")?;
        let backup = [Fingerprint {
            fingerprint: public(&test_key())?.fingerprint,
            algorithm: "ssh-ed25519".into(),
            source: LEGACY[0].into(),
            plain: true,
        }];
        let review = Review {
            user: target,
            recovery: fallback,
            settings: &disabled,
            recovery_settings: &allowed,
            existing: &[],
            backup: &backup,
            stamp: "original",
        };
        let entry = Entry {
            id: Uuid::new_v4(),
            key: public(&test_key())?,
            expires: now() + 120,
            managed: None,
        };
        let request = json!({"action":"revoke","id":entry.id,"prepared":now()});
        let mut keys = vec![entry.clone()];
        let plan = review.review(&request, &mut keys).await?;
        assert!(keys.is_empty());
        let approval = json!({"confirm":true,"verified_access":true,"plan":plan["plan"],"prepared":plan["prepared"]});
        confirm(&approval, &plan)?;
        let moved =
            Policy::from_effective(&effective.replace("2022", "2322"), Some(fallback), (9, 1));
        let fresh = Review {
            recovery_settings: &moved,
            ..review
        };
        let changed = fresh.review(&request, &mut vec![entry.clone()]).await?;
        assert!(confirm(&approval, &changed).is_err());
        let restricted = Policy::from_effective(
            &effective.replace("ssh-ed25519,", ""),
            Some(fallback),
            (9, 1),
        );
        assert!(
            Review {
                recovery_settings: &restricted,
                ..review
            }
            .recovery_keys("")
            .is_err()
        );
        let mut keys = vec![Entry {
            managed: Some(managed_keys::Metadata {
                name: "Laptop".into(),
                sources: vec![],
                replaces: None,
                assignment: None,
            }),
            ..entry
        }];
        let (proof, _) = review.key_plan(&request, &mut keys).await?;
        assert_eq!(proof["action"], "revoke");
        assert!(keys.is_empty());
        let grant = json!({"action":"grant","minutes":60,"key":test_key()});
        assert!(review.review(&grant, &mut keys).await.is_err());
        assert!(review.key_plan(&grant, &mut keys).await.is_err());
        Ok(())
    }
}
