//! Canonical OpenSSH entries owned by the human administrator. Legacy
//! temporary access can neither remove nor rewrite their restrictions.
use super::*;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use std::net::IpAddr;

const PREFIX: &str = "arivo-managed-v1:";
const MAX_SOURCES: usize = 16;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Metadata {
    pub name: String,
    pub sources: Vec<String>,
    pub replaces: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<Uuid>,
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && name.chars().count() <= 64
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || " ._@+-()#".contains(c))
        && name.chars().any(|c| c.is_alphanumeric())
        && !name.to_ascii_uppercase().contains("PRIVATE KEY")
        && !name.contains("-----BEGIN")
}

// No DNS, wildcards, negations or comma injection. Reject host bits rather
// than silently widening a user's IP address to an entire subnet.
fn source(raw: &str) -> Result<String> {
    let (address, prefix) = match raw.split_once('/') {
        Some((ip, mask)) => {
            ensure!(
                !mask.is_empty() && mask.bytes().all(|b| b.is_ascii_digit()),
                crate::language::Msg("server.ssh.cidr_prefix")
            );
            (
                ip,
                Some(mask.parse::<u32>().map_err(|error| {
                    crate::language::Msg("server.ssh.check_prefix").because(error)
                })?),
            )
        }
        None => (raw, None),
    };
    let ip: IpAddr = address
        .parse()
        .map_err(|error| crate::language::Msg("server.ssh.addresses").because(error))?;
    let (bits, zeros) = match ip {
        IpAddr::V4(v) => (32, u32::from(v).trailing_zeros()),
        IpAddr::V6(v) => {
            ensure!(
                v.to_ipv4_mapped().is_none(),
                crate::language::Msg("server.ssh.ipv4")
            );
            (128, u128::from(v).trailing_zeros())
        }
    };
    let prefix = prefix.unwrap_or(bits);
    ensure!(
        (1..=bits).contains(&prefix),
        crate::language::Msg("server.ssh.any_address")
    );
    ensure!(
        zeros >= bits - prefix,
        crate::language::Msg("server.ssh.cidr_start")
    );
    if prefix == bits {
        ensure!(
            !ip.is_unspecified() && !ip.is_multicast(),
            crate::language::Msg("server.ssh.client_address")
        );
        Ok(ip.to_string())
    } else {
        Ok(format!("{ip}/{prefix}"))
    }
}

fn sources(values: &[String]) -> Result<Vec<String>> {
    ensure!(
        values.len() <= MAX_SOURCES,
        crate::language::Text {
            key: "server.checks.limit",
            args: serde_json::json!({"limit": MAX_SOURCES})
        }
    );
    let mut list = BTreeSet::new();
    for raw in values {
        ensure!(
            list.insert(source(raw)?),
            crate::language::Msg("server.ssh.duplicate_address")
        );
    }
    Ok(list.into_iter().collect())
}

impl Metadata {
    pub(super) fn marker(&self, id: Uuid, expires: i64, options: &mut String) -> Result<String> {
        ensure!(
            valid_name(&self.name)
                && sources(&self.sources)? == self.sources
                && self.replaces != Some(id)
                && self.assignment.is_none_or(|id| !id.is_nil()),
            crate::language::Msg("server.ssh.key_name")
        );
        if !self.sources.is_empty() {
            options.push_str(&format!(",from=\"{}\"", self.sources.join(",")));
        }
        let info = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self)?);
        Ok(format!("{PREFIX}{id}:{expires}:{info}"))
    }

    pub(super) fn parse(marker: &str) -> Result<(Uuid, i64, Option<Self>)> {
        let (raw, advanced) = if let Some(raw) = marker.strip_prefix(PREFIX) {
            (raw, true)
        } else {
            (
                marker
                    .strip_prefix("arivo:")
                    .ok_or(crate::language::Msg("server.ssh.foreign_key"))?,
                false,
            )
        };
        let (id, rest) = raw
            .split_once(':')
            .ok_or(crate::language::Msg("server.ssh.entry"))?;
        let (expires, detail) = if advanced {
            let (time, encoded) = rest
                .split_once(':')
                .ok_or(crate::language::Msg("server.ssh.read_key"))?;
            let value: Self = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(encoded)?)?;
            (time, Some(value))
        } else {
            (rest, None)
        };
        Ok((Uuid::parse_str(id)?, expires.parse()?, detail))
    }
}

pub(crate) async fn permanent_keys(name: &str, uid: u32, paths: &[String]) -> Result<Vec<String>> {
    ensure!(
        valid_login(name),
        crate::language::Msg("server.ssh.local_user")
    );
    let entries = users(std::str::from_utf8(&runtime::read_limited(
        Path::new("/etc/passwd"),
        1024 * 1024,
    )?)?);
    let account = find(&entries, name)?;
    ensure!(
        account.uid == uid && account.login,
        crate::language::Msg("server.ssh.account_changed")
    );
    let settings = Policy {
        paths: paths.to_vec(),
        ..Default::default()
    };
    Ok(fingerprints(account, &settings)
        .await?
        .into_iter()
        .filter(|entry| entry.plain)
        .map(|entry| entry.fingerprint)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

pub(crate) fn check_managed_source(dir: &Path) -> Result<()> {
    scan(dir, 0, None, |_, _| Ok(()))
}

pub(crate) fn expirations(since: i64, until: i64) -> Result<Vec<(String, Uuid, i64)>> {
    let mut values = Vec::new();
    scan(Path::new(DIR), 0, None, |user, row| {
        if row.expires > 0 && (since..=until).contains(&row.expires) {
            ensure!(
                values.len() < 1024,
                crate::language::Msg("server.ssh.expiring")
            );
            values.push((user.user.clone(), row.id, row.expires));
        }
        Ok(())
    })?;
    Ok(values)
}

fn scan(
    dir: &Path,
    uid: u32,
    accounts: Option<&[User]>,
    mut visit: impl FnMut(&User, &Entry) -> Result<()>,
) -> Result<()> {
    let parent = dir
        .parent()
        .ok_or(crate::language::Msg("server.ssh.ssh_parent"))?;
    ensure!(
        parent.canonicalize()? == parent && !dir.is_symlink(),
        crate::language::Msg("server.ssh.redirected")
    );
    secure_file(parent, uid, true)?;
    if !dir.try_exists()? {
        return Ok(());
    }
    let directory = secure_file(dir, uid, true)?;
    ensure!(
        directory.metadata()?.mode() & 1 != 0,
        crate::language::Msg("server.ssh.key_dir")
    );
    let mut files = fs::read_dir(dir)?.peekable();
    if files.peek().is_none() {
        return Ok(());
    }
    let entries;
    let accounts = if let Some(list) = accounts {
        list
    } else {
        entries = users(std::str::from_utf8(&runtime::read_limited(
            Path::new("/etc/passwd"),
            1024 * 1024,
        )?)?);
        &entries
    };
    for file in files {
        let file = file?;
        ensure!(
            file.file_type()?.is_file(),
            crate::language::Msg("server.ssh.unknown_object")
        );
        let name = file.file_name();
        let name = name
            .to_str()
            .ok_or(crate::language::Msg("server.ssh.key_filename"))?;
        let login = name
            .rsplit_once('-')
            .ok_or(crate::language::Msg("server.ssh.foreign_file"))?
            .0;
        let user = find(accounts, login)?;
        ensure!(
            user.eligible() && name == user.file(),
            crate::language::Msg("server.ssh.other_account")
        );
        let (rows, _) = read_managed(dir, user, uid)?;
        ensure!(
            rows.is_empty() || file.metadata()?.mode() & 4 != 0,
            crate::language::Msg("server.ssh.key_access")
        );
        for row in &rows {
            visit(user, row)?;
        }
    }
    Ok(())
}

pub(super) fn check_fields(request: &Value, fields: &[&str]) -> Result<()> {
    let values = request
        .as_object()
        .ok_or(crate::language::Msg("server.ssh.action_parameters"))?;
    ensure!(
        values.keys().all(|k| matches!(
            k.as_str(),
            "request_id"
                | "user"
                | "recovery"
                | "prepared"
                | "plan"
                | "verified_access"
                | "confirm"
        ) || fields.contains(&k.as_str())),
        crate::language::Msg("server.ssh.action_check")
    );
    Ok(())
}

impl Review<'_> {
    pub(super) async fn key_plan(
        &self,
        request: &Value,
        rows: &mut Vec<Entry>,
    ) -> Result<(Value, Uuid)> {
        let clock = now();
        let at = prepared(request, clock)?;
        ensure!(
            self.user.eligible()
                && (self.settings.managed
                    || (request["action"] == "revoke" && self.settings.revocable))
                && self.settings.known_sources,
            crate::language::Msg("server.ssh.key_sources")
        );
        let action = text(request, "action")?;
        let previous = match action {
            "grant" => {
                check_fields(
                    request,
                    &[
                        "action",
                        "name",
                        "key",
                        "expires",
                        "sources",
                        "confirm_permanent",
                        "assignment",
                    ],
                )?;
                None
            }
            "rotate" | "revoke" => {
                let fields: &[_] = if action == "revoke" {
                    &["action", "id", "assignment"]
                } else {
                    &[
                        "action",
                        "id",
                        "name",
                        "key",
                        "expires",
                        "sources",
                        "confirm_permanent",
                        "assignment",
                    ]
                };
                check_fields(request, fields)?;
                let id = Uuid::parse_str(text(request, "id")?).map_err(|error| {
                    crate::language::Msg("server.ssh.choose_key").because(error)
                })?;
                let index = rows
                    .iter()
                    .position(|row| row.id == id && row.managed.is_some())
                    .ok_or(crate::language::Msg("server.ssh.named_missing"))?;
                Some(index)
            }
            _ => bail!(crate::language::Msg("server.ssh.named_action")),
        };
        let old = previous.map(|index| &rows[index]);
        let inherited = old.and_then(|row| row.managed.as_ref()?.assignment);
        let assignment = if request["assignment"].is_null() {
            inherited
        } else {
            let id = Uuid::parse_str(text(request, "assignment")?)
                .map_err(|error| crate::language::Msg("server.ssh.assignment").because(error))?;
            ensure!(
                !id.is_nil()
                    && (inherited == Some(id) || inherited.is_none() && action != "revoke"),
                crate::language::Msg("server.ssh.assignment_changed")
            );
            Some(id)
        };
        let entry = if action == "revoke" {
            old.ok_or(crate::language::Msg("server.ssh.revoke_key"))?
                .clone()
        } else {
            ensure!(
                rows.len() < 128,
                crate::language::Msg("server.ssh.key_limit")
            );
            let name = text(request, "name")?.trim().to_owned();
            ensure!(
                valid_name(&name),
                crate::language::Msg("server.ssh.friendly_name")
            );
            let addresses: Vec<String> = serde_json::from_value(request["sources"].clone())
                .map_err(|error| crate::language::Msg("server.ssh.address_list").because(error))?;
            let sources = sources(&addresses)?;
            let expires = request["expires"]
                .as_i64()
                .ok_or(crate::language::Msg("server.ssh.exact_end"))?;
            ensure!(
                expires == 0
                    || (expires >= clock + 60
                        && time::OffsetDateTime::from_unix_timestamp(expires).is_ok()),
                crate::language::Msg("server.ssh.one_minute")
            );
            let (normalized, fingerprint) = normalized_public(text(request, "key")?)?;
            let key = Public {
                normalized,
                fingerprint,
            };
            let valid = valid_keys(&format!("{}\n", key.normalized)).await?;
            ensure!(
                valid.contains(&key.fingerprint),
                crate::language::Msg("server.ssh.rsa")
            );
            ensure!(
                !self
                    .existing
                    .iter()
                    .any(|entry| entry.fingerprint == key.fingerprint),
                crate::language::Msg("server.ssh.standard_file")
            );
            ensure!(
                !rows
                    .iter()
                    .any(|entry| entry.key.fingerprint == key.fingerprint),
                crate::language::Msg("server.ssh.in_arivo")
            );
            let replaces = old.map(|entry| entry.id);
            if let Some(id) = replaces {
                ensure!(
                    !rows.iter().any(|entry| !entry.expired(clock)
                        && entry
                            .managed
                            .as_ref()
                            .is_some_and(|meta| meta.replaces == Some(id))),
                    crate::language::Msg("server.ssh.rotation")
                );
            }
            Entry {
                key,
                id: Uuid::new_v4(),
                expires,
                managed: Some(Metadata {
                    name,
                    sources,
                    replaces,
                    assignment,
                }),
            }
        };
        let recovery_keys = self.recovery_keys(&entry.key.fingerprint)?;
        if let Some(previous) = old
            && action == "rotate"
        {
            ensure!(
                recovery_keys
                    .iter()
                    .any(|f| **f != previous.key.fingerprint),
                crate::language::Msg("server.ssh.rotation_recovery")
            );
        }
        let mut proof = entry.summary();
        // A new UUID is assigned on publication only. The reviewed identity
        // is the public fingerprint and every effective restriction.
        if action != "revoke" {
            proof["id"] = Value::Null;
        }
        proof["action"] = json!(action);
        proof["user"] = json!(self.user.user);
        proof["uid"] = json!(self.user.uid);
        proof["recovery"] = json!(self.recovery.user);
        proof["prepared"] = json!(at);
        proof["previous"] = if action == "rotate" {
            json!(old.map(Entry::summary))
        } else {
            Value::Null
        };
        proof["plan"] = json!(digest(serde_json::to_vec(&(
            "ssh-key-v1",
            &proof,
            self.user,
            &self.user.home,
            &self.settings.stamp,
            self.recovery,
            &self.recovery.home,
            &self.recovery_settings.stamp,
            self.existing,
            recovery_keys,
            self.stamp,
        ))?));
        let id = entry.id;
        if action == "revoke" {
            rows.retain(|row| row.id != id);
        } else {
            // Validate the exact next line before showing a plan. Rotation
            // deliberately keeps the previous key until an explicit revoke.
            entry.line()?;
            if let Some(index) = previous
                && let Some(meta) = rows[index].managed.as_mut()
            {
                meta.assignment = assignment;
            }
            rows.push(entry);
        }
        Ok((proof, id))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_key;
    use super::*;
    fn audit_source(dir: &Path, uid: u32, accounts: &[User]) -> Result<()> {
        scan(dir, uid, Some(accounts), |_, _| Ok(()))
    }
    const USERS: &str = "root:x:0:0::/root:/bin/bash\narivo-bot:x:1751:1751::/home/arivo-bot:/bin/bash\nanna:x:1051:1051::/home/anna:/bin/bash";
    const EFFECTIVE: &str = "pubkeyauthentication yes\npubkeyacceptedalgorithms ssh-ed25519\nauthorizedkeysfile .ssh/authorized_keys /etc/ssh/arivo-keys/%u-%U\nauthorizedkeyscommand none";

    fn account<'a>(
        list: &'a [User],
        policy: &'a Policy,
        permanent: &'a [Fingerprint],
        stamp: &'a str,
    ) -> Review<'a> {
        Review {
            user: find(list, "anna").unwrap(),
            recovery: find(list, "anna").unwrap(),
            settings: policy,
            recovery_settings: policy,
            existing: permanent,
            backup: permanent,
            stamp,
        }
    }

    #[test]
    fn only_exact_host_addresses_and_canonical_cidr_reach_authorized_keys() -> Result<()> {
        assert_eq!(source("2001:0db8:0::/48")?, "2001:db8::/48");
        assert_eq!(source("192.0.2.9/32")?, "192.0.2.9");
        assert_eq!(source("::1/128")?, "::1");
        for bad in [
            "",
            "*.example.org",
            "192.0.2.1/24",
            "2001:db8::3/64",
            "::/0",
            "0.0.0.0/0",
            "::ffff:127.0.0.1",
            "127.0.0.1\\",
            "127.0.0.1\",command=\"false",
            "192.0.2.1/33",
            "::/129",
            "!192.0.2.1",
            "127.0.0.1,::1",
            "ff02::1",
        ] {
            assert!(source(bad).is_err(), "{bad}");
        }
        assert!(sources(&["::1".into(), "0::1/128".into()]).is_err());
        assert!(sources(&vec!["192.0.2.1".into(); 17]).is_err());
        for bad in [
            "",
            "   ",
            "\u{202e}Public",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "name\nmore",
            "<test>",
        ] {
            assert!(!valid_name(bad));
        }
        assert!(valid_name("Рабочий ПК #1"));
        assert!(
            !Policy::from_effective(
                &EFFECTIVE.replace("none", "/usr/local/bin/keys"),
                None,
                (9, 1)
            )
            .known_sources
        );
        assert!(
            !Policy::from_effective(
                &EFFECTIVE.replace(".ssh/authorized_keys", ".ssh/authorized_keys /external/%u"),
                None,
                (9, 1)
            )
            .known_sources
        );
        Ok(())
    }

    #[tokio::test]
    async fn named_rotation_preserves_temporary_grants_and_assignment_until_explicit_revoke()
    -> Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("managed");
        let uid = temp.path().metadata()?.uid();
        let list = users(USERS);
        let user = find(&list, "anna")?;
        assert_eq!(user.user, "anna");
        let config = Policy::from_effective(EFFECTIVE, Some(user), (9, 1));
        let original = test_key();
        let backup = vec![Fingerprint {
            fingerprint: public(&original)?.fingerprint,
            algorithm: "ssh-ed25519".into(),
            plain: true,
            source: LEGACY[0].into(),
        }];
        let first_key = test_key();
        let rescue = &backup[0].fingerprint;
        let assignment = Uuid::new_v4();
        let request = json!({"action":"grant","user":"anna","recovery":"anna","name":"Рабочий ПК #1",
            "key":first_key,"expires":0,"sources":["2001:db8::/48","192.0.2.4"],"assignment":assignment,"prepared":now()});
        let (_, stamp) = read_managed(&dir, user, uid)?;
        let input = account(&list, &config, &backup, &stamp);
        let mut rows = Vec::new();
        let (proof, id) = input.key_plan(&request, &mut rows).await?;
        assert!(proof["permanent"] == true && proof["expired"] == false && proof["id"].is_null());
        assert_eq!(proof["assignment"], json!(assignment));
        assert_eq!(proof["sources"], json!(["192.0.2.4", "2001:db8::/48"]));
        assert!(!proof.to_string().contains("ephemeral") && !proof.to_string().contains(rescue));
        assert!(
            !proof
                .to_string()
                .contains(first_key.split_whitespace().nth(1).unwrap())
        );
        assert!(!dir.exists());
        let mut apply = request.clone();
        apply["plan"] = proof["plan"].clone();
        apply["verified_access"] = json!(true);
        apply["confirm"] = json!(true);
        assert!(confirm(&apply, &proof).is_err());
        apply["confirm_permanent"] = json!(true);
        let (checked, _) = input.key_plan(&apply, &mut Vec::new()).await?;
        confirm(&apply, &checked)?;
        let mut other = apply.clone();
        other["sources"] = json!([]);
        assert!(confirm(&other, &input.key_plan(&other, &mut Vec::new()).await?.0).is_err());
        assert!(input.key_plan(&request, &mut rows).await.is_err());
        assert!(input.review(&request, &mut rows).await.is_err());
        let grant = json!({"action":"grant","minutes":30,"key":test_key()});
        input.review(&grant, &mut rows).await?;
        assert_eq!(rows.len(), 2);
        let short = rows[1].clone();
        let old = rows[0].line()?;
        assert!(old.starts_with("restrict,pty,from=\"192.0.2.4,2001:db8::/48\" ssh-ed25519 "));
        assert!(!old.contains("expiry-time") && !old.contains("ephemeral"));
        publish(&dir, user, uid, &rows, &stamp)?;
        audit_source(&dir, uid, &list)?;
        let (mut rows, stamp) = read_managed(&dir, user, uid)?;
        let input = account(&list, &config, &backup, &stamp);
        assert!(
            input
                .review(&json!({"action":"revoke","id":id}), &mut rows)
                .await
                .is_err()
        );
        assert!(
            input
                .key_plan(&json!({"action":"revoke","id":short.id}), &mut rows)
                .await
                .is_err()
        );
        let expires = now() + 180 * 86400;
        let mut rotate = json!({"action":"rotate","id":id,"name":"Ноутбук","key":test_key(),
            "expires":expires,"sources":[],"prepared":now()});
        let (comparison, new) = input.key_plan(&rotate, &mut rows).await?;
        assert_eq!(comparison["previous"]["id"], json!(id));
        assert_eq!(comparison["assignment"], json!(assignment));
        assert_eq!(comparison["expires"], expires);
        assert_eq!(rows[0].line()?, old);
        assert_eq!(rows[1].line()?, short.line()?);
        assert_eq!(rows[2].summary()["assignment"], json!(assignment));
        assert_eq!(rows[2].summary()["replaces"], json!(id));
        assert!(rows[2].line()?.contains(",expiry-time=\"") && !rows[2].line()?.contains(",from="));
        rotate["key"] = json!(test_key());
        assert!(input.key_plan(&rotate, &mut rows).await.is_err());
        publish(&dir, user, uid, &rows, &stamp)?;
        assert!(publish(&dir, user, uid, &[], &stamp).is_err());
        let (mut rows, stamp) = read_managed(&dir, user, uid)?;
        let input = account(&list, &config, &backup, &stamp);
        assert!(
            input
                .key_plan(
                    &json!({"action":"revoke","id":id,"assignment":Uuid::new_v4()}),
                    &mut rows
                )
                .await
                .is_err()
        );
        let (removed, _) = input
            .key_plan(
                &json!({"action":"revoke","id":id,"assignment":assignment}),
                &mut rows,
            )
            .await?;
        assert_eq!(removed["id"], json!(id));
        assert!(removed["permanent"] == true);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].line()?, short.line()?);
        assert_eq!(rows[1].id, new);
        publish(&dir, user, uid, &rows, &stamp)?;
        assert!(!fs::read_to_string(dir.join(user.file()))?.contains(&id.to_string()));
        fs::write(dir.join(user.file()), old.replace("192.0.2.4", "192.0.2.5"))?;
        assert!(audit_source(&dir, uid, &list).is_err());
        assert!(read_managed(&dir, user, uid).is_err());
        Ok(())
    }

    #[tokio::test]
    async fn named_grants_refuse_private_input_unknown_files_and_missing_recovery() -> Result<()> {
        let list = users(USERS);
        let config = Policy::from_effective(EFFECTIVE, None, (9, 1));
        let external = test_key();
        let backup = [Fingerprint {
            fingerprint: public(&external)?.fingerprint,
            algorithm: "ssh-ed25519".into(),
            plain: true,
            source: LEGACY[0].into(),
        }];
        let input = account(&list, &config, &backup, "clean");
        let base = json!({"action":"grant","name":"Laptop","key":test_key(),"expires":now()+86400*5,"sources":[]});
        for (field, invalid) in [
            ("key", json!(external)),
            ("key", json!("-----BEGIN OPENSSH PRIVATE KEY-----")),
            ("key", json!(format!("{} private key", test_key()))),
            ("key", json!(format!("{}\n{}", test_key(), test_key()))),
            ("key", json!(format!("no-pty {}", test_key()))),
            ("expires", json!(-1)),
            ("expires", json!(now() + 2)),
            ("expires", json!(i64::MAX)),
            ("prepared", json!(now() - 901)),
            ("prepared", json!("invalid")),
            ("assignment", json!("not-an-assignment")),
            ("sources", json!(["host.example"])),
            ("minutes", json!(30)),
        ] {
            let mut request = base.clone();
            request[field] = invalid;
            assert!(
                input.key_plan(&request, &mut Vec::new()).await.is_err(),
                "{field}"
            );
        }
        for account in [find(&list, "root")?, find(&list, "arivo-bot")?] {
            let blocked = Review {
                user: account,
                ..input
            };
            assert!(blocked.key_plan(&base, &mut Vec::new()).await.is_err());
        }
        let unsafe_access = Review {
            backup: &[],
            ..input
        };
        assert!(
            unsafe_access
                .key_plan(&base, &mut Vec::new())
                .await
                .is_err()
        );
        assert!(
            crate::ssh_access::permanent_keys("../invalid", 123, &[])
                .await
                .is_err()
        );
        let tmp = tempfile::tempdir()?;
        let uid = tmp.path().metadata()?.uid();
        let dir = tmp.path().join("managed");
        audit_source(&dir, uid, &list)?;
        fs::create_dir(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755))?;
        let foreign = dir.join("external");
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&dir, &link)?;
        assert!(crate::ssh_access::check_managed_source(&link).is_err());
        fs::write(&foreign, "# foreign\n")?;
        assert!(audit_source(&dir, uid, &list).is_err());
        assert_eq!(fs::read_to_string(foreign)?, "# foreign\n");
        Ok(())
    }
}
