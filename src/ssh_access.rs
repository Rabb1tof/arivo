//! SSH access on one server. This helper never edits sshd_config or a
//! user's home. OpenSSH enforces time and source restrictions even when
//! the hub and agent are both stopped.
use crate::{
    broker::{self, Task, output, program},
    language::{Msg, Text},
    node::Node,
    now, runtime,
    util::{digest, field, text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    io::{ErrorKind, Read},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncWriteExt, time::timeout};
use uuid::Uuid;

#[path = "ssh_managed_keys.rs"]
mod managed_keys;
#[path = "ssh_recovery.rs"]
mod recovery;
#[path = "ssh_sessions.rs"]
mod ssh_sessions;
pub(crate) use managed_keys::{check_managed_source, expirations, permanent_keys};

const DIR: &str = "/etc/ssh/arivo-keys";
const SOURCE: &str = "/etc/ssh/arivo-keys/%u-%U";
const SSHD: &str = "/usr/sbin/sshd";
const KEYGEN: &str = "/usr/bin/ssh-keygen";
const LEGACY: [&str; 2] = [".ssh/authorized_keys", ".ssh/authorized_keys2"];
const MAX_FILE: u64 = 256 * 1024;
#[derive(Clone, Serialize)]
struct User {
    user: String,
    uid: u32,
    #[serde(skip)]
    gid: u32,
    shell: String,
    login: bool,
    #[serde(skip)]
    home: PathBuf,
}
impl User {
    fn eligible(&self) -> bool {
        self.login
            && (1000..60000).contains(&self.uid)
            && self.user != "root"
            && self.user != "arivo"
            && self.user != "nobody"
            && !self.user.starts_with("arivo-")
    }
    fn file(&self) -> String {
        format!("{}-{}", self.user, self.uid)
    }
}
pub(crate) fn valid_login(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0] != b'-'
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && s != "."
        && s != ".."
}
fn users(raw: &str) -> Vec<User> {
    let mut list = raw
        .lines()
        .filter_map(|line| {
            let p = line.split(':').collect::<Vec<_>>();
            let [name, _, uid, gid, _, home, shell] = p.as_slice() else {
                return None;
            };
            if !valid_login(name) || shell.len() > 160 {
                return None;
            }
            let uid = uid.parse::<u32>().ok()?;
            let login = (uid == 0 || (1000..60000).contains(&uid))
                && !matches!(
                    shell.rsplit('/').next().unwrap_or(""),
                    "" | "nologin" | "false" | "sync" | "shutdown" | "halt"
                );
            Some(User {
                user: name.to_string(),
                uid,
                gid: gid.parse().ok()?,
                shell: shell.to_string(),
                login,
                home: PathBuf::from(home),
            })
        })
        .collect::<Vec<_>>();
    list.sort_by(|a, b| (!a.login, &a.user).cmp(&(!b.login, &b.user)));
    list
}
fn find<'a>(list: &'a [User], name: &str) -> Result<&'a User> {
    let account = list
        .iter()
        .find(|u| u.user == name)
        .ok_or(crate::language::Msg("server.ssh.local_user"))?;
    ensure!(
        list.iter()
            .filter(|u| u.user == name || u.uid == account.uid)
            .count()
            == 1,
        crate::language::Msg("server.ssh.ambiguous_user")
    );
    Ok(account)
}

#[derive(Clone, Default)]
struct Policy {
    paths: Vec<String>,
    managed: bool,
    revocable: bool,
    timed_keys: bool,
    recovery: recovery::Rules,
    enabled: bool,
    reason: Option<Msg>,
    known_sources: bool,
    stamp: String,
}
const UTC_REQUIRED: Msg = Msg("server.ssh_check.utc");

impl Policy {
    fn from_effective(raw: &str, user: Option<&User>, version: (u32, u32)) -> Self {
        let timed_keys = version >= crate::ssh_config::UTC_EXPIRY;
        let get = |key: &str| {
            raw.lines()
                .find_map(|line| crate::ssh_config::directive(line, key))
                .unwrap_or("")
        };
        let paths = get("authorizedkeysfile")
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let enabled = get("pubkeyauthentication") == "yes"
            && !user.is_some_and(|u| {
                u.uid == 0 && matches!(get("permitrootlogin"), "no" | "forced-commands-only")
            });
        let managed = paths
            .iter()
            .any(|p| p == SOURCE || user.is_some_and(|u| *p == format!("{DIR}/{}", u.file())));
        let known = paths.iter().any(|p| LEGACY.contains(&p.as_str()));
        let known_sources = paths.iter().all(|p| {
            LEGACY.contains(&p.as_str())
                || p == SOURCE
                || user.is_some_and(|u| *p == format!("{DIR}/{}", u.file()))
        }) && matches!(get("authorizedkeyscommand"), "" | "none");
        let reason = if !enabled {
            Some(Msg("server.ssh_check.key_disabled"))
        } else if !timed_keys {
            Some(UTC_REQUIRED)
        } else if !known {
            Some(Msg("server.ssh_check.sources"))
        } else if !managed {
            Some(Msg("server.ssh_check.setup"))
        } else {
            None
        };
        Self {
            paths,
            managed: reason.is_none(),
            // A 9.0 host may have grants created by a previous version.
            revocable: managed && known && version >= (9, 0),
            timed_keys,
            recovery: recovery::Rules::parse(raw),
            enabled,
            reason,
            known_sources,
            stamp: digest(raw),
        }
    }
    fn suggestion(&self) -> String {
        if self.enabled
            && self.timed_keys
            && !self.paths.is_empty()
            && self.paths.iter().all(|p| LEGACY.contains(&p.as_str()))
        {
            format!("AuthorizedKeysFile {} {SOURCE}", self.paths.join(" "))
        } else {
            String::new()
        }
    }
}
async fn policy(user: Option<&User>) -> Result<Policy> {
    output(program(SSHD).arg("-t"), 4, 4096)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.config").because(error))?;
    let version = timeout(Duration::from_secs(3), program(SSHD).arg("-V").output()).await??;
    let version = crate::ssh_config::openssh_version(&String::from_utf8_lossy(&version.stderr))
        .unwrap_or_default();
    // Match LocalPort makes even a global -T fail without a nonzero test
    // port. Only Port and ListenAddress are read from this first pass. Both
    // are global directives. Never use these provisional rules for a login.
    let probe = output(program(SSHD).args(["-T", "-C", "lport=1"]), 4, 256 * 1024).await?;
    let context = recovery::criteria(std::str::from_utf8(&probe)?, user)?;
    let raw = output(program(SSHD).args(["-T", "-C", &context]), 4, 256 * 1024).await?;
    ensure!(
        context == recovery::criteria(std::str::from_utf8(&raw)?, user)?,
        crate::language::Msg("server.ssh.port_changed")
    );
    Ok(Policy::from_effective(
        std::str::from_utf8(&raw)?,
        user,
        version,
    ))
}
async fn inspect_policy(user: Option<&User>) -> Policy {
    policy(user).await.unwrap_or_else(|_| Policy {
        reason: Some(Msg("server.ssh_check.inspect")),
        ..Default::default()
    })
}

#[derive(Clone)]
struct Public {
    normalized: String,
    fingerprint: String,
}

pub(crate) fn normalized_public(line: &str) -> Result<(String, String)> {
    let key = public(line)?;
    Ok((key.normalized, key.fingerprint))
}

fn public(line: &str) -> Result<Public> {
    let line = line.trim();
    ensure!(
        line.len() <= 16384
            && !line.contains(['\n', '\r', '\0'])
            && !line.to_ascii_uppercase().contains("PRIVATE KEY"),
        crate::language::Msg("server.ssh.one_public")
    );
    let mut parts = line.split_ascii_whitespace();
    let alg = parts.next().unwrap_or("");
    ensure!(
        matches!(
            alg,
            "ssh-ed25519"
                | "ssh-rsa"
                | "ecdsa-sha2-nistp256"
                | "ecdsa-sha2-nistp384"
                | "ecdsa-sha2-nistp521"
                | "sk-ssh-ed25519@openssh.com"
                | "sk-ecdsa-sha2-nistp256@openssh.com"
        ),
        crate::language::Msg("server.ssh.key_algorithm")
    );
    let encoded = parts
        .next()
        .ok_or(crate::language::Msg("server.ssh.key_line"))?;
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|error| crate::language::Msg("server.ssh.key_encoding").because(error))?;
    ensure!(
        bytes.len() > 4 + alg.len()
            && bytes[..4] == (alg.len() as u32).to_be_bytes()
            && bytes[4..4 + alg.len()] == *alg.as_bytes(),
        crate::language::Msg("server.ssh.key_type")
    );
    Ok(Public {
        normalized: format!("{alg} {encoded}"),
        fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(bytes))),
    })
}

// Remove a single leading options field, including quoted whitespace.
// Never accept comments, CA lines or malformed text as a fallback method.
fn key_record(line: &str) -> Option<(Public, bool)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    if let Ok(key) = public(line) {
        return Some((key, true));
    }
    let (mut quote, mut escaped) = (false, false);
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            quote = !quote
        }
        if ch.is_ascii_whitespace() && !quote {
            return public(&line[i..]).ok().map(|key| (key, false));
        }
    }
    None
}

async fn valid_keys(lines: &str) -> Result<BTreeSet<String>> {
    if lines.is_empty() {
        return Ok(BTreeSet::new());
    }
    ensure!(
        lines.len() <= MAX_FILE as usize * 2,
        crate::language::Msg("server.ssh.key_count")
    );
    let mut child = program(KEYGEN)
        .args(["-l", "-E", "sha256", "-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut input = child
        .stdin
        .take()
        .ok_or(crate::language::Msg("server.ssh.keygen_input"))?;
    let raw = timeout(Duration::from_secs(4), async {
        let (sent, output) = tokio::join!(
            async move { input.write_all(lines.as_bytes()).await },
            child.wait_with_output()
        );
        sent?;
        output
    })
    .await??;
    ensure!(
        raw.status.success(),
        crate::language::Msg("server.ssh.invalid_key")
    );
    Ok(std::str::from_utf8(&raw.stdout)?
        .lines()
        .filter_map(|line| {
            let mut p = line.split_ascii_whitespace();
            let bits = p.next()?.parse::<u32>().ok()?;
            let id = p.next()?;
            let alg = p.next_back()?;
            (bits >= 256 && id.starts_with("SHA256:") && (alg != "(RSA)" || bits >= 2048))
                .then(|| id.to_owned())
        })
        .collect())
}

#[derive(Clone, Serialize, Deserialize)]
struct Fingerprint {
    fingerprint: String,
    algorithm: String,
    plain: bool,
    source: String,
}
fn secure_file(path: &Path, uid: u32, dir: bool) -> Result<fs::File> {
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK | if dir { libc::O_DIRECTORY } else { 0 };
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        (meta.uid() == uid || meta.uid() == 0)
            && meta.mode() & 0o022 == 0
            && if dir {
                meta.is_dir()
            } else {
                meta.is_file() && meta.nlink() == 1 && meta.len() <= MAX_FILE
            },
        crate::language::Msg("server.ssh.key_permissions")
    );
    Ok(file)
}
fn at(file: &fs::File, name: &str) -> PathBuf {
    Path::new("/proc/self/fd")
        .join(file.as_raw_fd().to_string())
        .join(name)
}
fn missing(err: &anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == ErrorKind::NotFound)
}
async fn original(home: &Path, uid: u32) -> Result<Vec<Fingerprint>> {
    let home = secure_file(home, uid, true)?;
    let ssh = match secure_file(&at(&home, ".ssh"), uid, true) {
        Ok(f) => f,
        Err(e) if missing(&e) => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut records = vec![];
    let mut lines = String::new();
    for file in LEGACY {
        let keyfile = match secure_file(&at(&ssh, file.trim_start_matches(".ssh/")), uid, false) {
            Ok(f) => f,
            Err(e) if missing(&e) => continue,
            Err(e) => return Err(e),
        };
        let mut raw = Vec::new();
        keyfile.take(MAX_FILE + 1).read_to_end(&mut raw)?;
        ensure!(
            raw.len() <= MAX_FILE as usize,
            crate::language::Msg("server.ssh.file_size")
        );
        for (key, plain) in String::from_utf8_lossy(&raw).lines().filter_map(key_record) {
            ensure!(
                records.len() < 512,
                crate::language::Msg("server.ssh.file_keys")
            );
            lines.push_str(&key.normalized);
            lines.push('\n');
            records.push(Fingerprint {
                source: file.into(),
                algorithm: key
                    .normalized
                    .split_once(' ')
                    .ok_or(crate::language::Msg("server.ssh.check_type"))?
                    .0
                    .into(),
                fingerprint: key.fingerprint,
                plain,
            });
        }
    }
    let verified = valid_keys(&lines).await?;
    records.retain(|v| verified.contains(&v.fingerprint));
    Ok(records)
}

// The normal broker retains ProtectHome=true. This CLI subcommand runs in a
// transient read-only service as the account itself and returns hashes only.
pub async fn read_public(name: &str) -> Result<()> {
    ensure!(
        valid_login(name),
        crate::language::Msg("server.ssh.username")
    );
    let list = users(&fs::read_to_string("/etc/passwd")?);
    let u = find(&list, name)?;
    // SAFETY: geteuid has no arguments and returns a scalar, not a pointer.
    ensure!(
        unsafe { libc::geteuid() } == u.uid,
        crate::language::Msg("server.ssh.account")
    );
    ensure!(
        u.login
            && (u.home == Path::new("/home").join(&u.user)
                || (u.eligible() && u.home == crate::linux_accounts::home(&u.user))
                || (u.uid == 0 && u.home == Path::new("/root"))),
        crate::language::Msg("server.ssh.home")
    );
    let keys = original(&u.home, u.uid).await?;
    crate::util::print_line(serde_json::to_string(&keys)?)?;
    Ok(())
}
async fn fingerprints(user: &User, settings: &Policy) -> Result<Vec<Fingerprint>> {
    ensure!(user.login, crate::language::Msg("server.ssh.no_shell"));
    // systemd may still be starting the isolated unit when the CLI's read
    // budget expires. Allow startup separately from its 8-second runtime.
    let raw = output(
        program("/usr/bin/systemd-run").args([
            "--quiet",
            "--collect",
            "--wait",
            "--pipe",
            "--no-ask-password",
            &format!("--uid={}", user.uid),
            "--property=ProtectHome=read-only",
            "--property=ProtectSystem=strict",
            "--property=PrivateTmp=true",
            "--property=PrivateDevices=true",
            "--property=PrivateNetwork=true",
            "--property=NoNewPrivileges=true",
            "--property=RuntimeMaxSec=8s",
            "--",
            "/usr/local/bin/arivo",
            "ssh-public",
            "--user",
            &user.user,
        ]),
        25,
        128 * 1024,
    )
    .await?;
    let mut values: Vec<Fingerprint> = serde_json::from_slice(&raw)?;
    values.retain(|v| settings.paths.contains(&v.source));
    Ok(values)
}

#[derive(Clone)]
struct Entry {
    key: Public,
    id: Uuid,
    expires: i64,
    managed: Option<managed_keys::Metadata>,
}
impl Entry {
    fn expired(&self, at: i64) -> bool {
        self.expires != 0 && self.expires <= at
    }

    fn line(&self) -> Result<String> {
        ensure!(
            self.expires > 0 || self.expires == 0 && self.managed.is_some(),
            crate::language::Msg("server.ssh.expiry")
        );
        let mut options = String::from("restrict,pty");
        if self.expires > 0 {
            let t = time::OffsetDateTime::from_unix_timestamp(self.expires)?;
            options.push_str(&format!(
                ",expiry-time=\"{:04}{:02}{:02}{:02}{:02}{:02}Z\"",
                t.year(),
                u8::from(t.month()),
                t.day(),
                t.hour(),
                t.minute(),
                t.second()
            ));
        }
        let marker = if let Some(meta) = &self.managed {
            meta.marker(self.id, self.expires, &mut options)?
        } else {
            format!("arivo:{}:{}", self.id, self.expires)
        };
        let line = format!("{options} {} {marker}\n", self.key.normalized);
        ensure!(
            line.len() <= 8192,
            crate::language::Msg("server.ssh.long_line")
        );
        Ok(line)
    }
    fn parse(raw: &str) -> Result<Self> {
        let fields = raw.split_ascii_whitespace().collect::<Vec<_>>();
        let [_, alg, key, marker] = fields.as_slice() else {
            bail!(crate::language::Msg("server.ssh.unexpected"))
        };
        let (id, expires, managed) = managed_keys::Metadata::parse(marker)?;
        let entry = Self {
            key: public(&format!("{alg} {key}"))?,
            id,
            expires,
            managed,
        };
        ensure!(
            entry.line()? == raw,
            crate::language::Msg("server.ssh.external")
        );
        Ok(entry)
    }
    fn summary(&self) -> Value {
        let mut summary = json!({"fingerprint":self.key.fingerprint,"id":self.id,"expires":self.expires,"expired":self.expired(now())});
        if let Some(meta) = &self.managed {
            summary["name"] = json!(meta.name);
            summary["sources"] = json!(meta.sources);
            summary["replaces"] = json!(meta.replaces);
            summary["assignment"] = json!(meta.assignment);
            summary["permanent"] = json!(self.expires == 0);
        }
        summary
    }
}
fn read_managed(dir: &Path, u: &User, uid: u32) -> Result<(Vec<Entry>, String)> {
    let empty = || Ok((Vec::new(), digest("")));
    let root = match secure_file(dir, uid, true) {
        Ok(f) => f,
        Err(e) if missing(&e) => return empty(),
        Err(e) => return Err(e),
    };
    let file = match secure_file(&at(&root, &u.file()), uid, false) {
        Ok(f) => f,
        Err(e) if missing(&e) => return empty(),
        Err(e) => return Err(e),
    };
    let mut raw = String::new();
    file.take(MAX_FILE + 1).read_to_string(&mut raw)?;
    ensure!(
        raw.len() <= MAX_FILE as usize,
        crate::language::Msg("server.ssh.managed_size")
    );
    let rows = raw
        .split_inclusive('\n')
        .map(Entry::parse)
        .collect::<Result<Vec<_>>>()?;
    let mut ids = BTreeSet::new();
    ensure!(
        rows.len() <= 128 && rows.iter().all(|row| ids.insert(row.id)),
        crate::language::Msg("server.ssh.managed_ids")
    );
    Ok((rows, digest(raw)))
}
fn publish(dir: &Path, u: &User, uid: u32, rows: &[Entry], stamp: &str) -> Result<()> {
    let parent = dir
        .parent()
        .ok_or(crate::language::Msg("server.ssh.parent"))?;
    ensure!(
        parent.canonicalize()? == parent,
        crate::language::Msg("server.ssh.redirected")
    );
    secure_file(parent, uid, true)?;
    if !dir.try_exists()? {
        fs::create_dir(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    }
    let (_, actual) = read_managed(dir, u, uid)?;
    ensure!(
        actual == stamp,
        crate::language::Msg("server.ssh.list_changed")
    );
    let mut body = String::new();
    for row in rows {
        body.push_str(&row.line()?);
    }
    ensure!(
        body.len() <= MAX_FILE as usize && rows.len() <= 128,
        crate::language::Msg("server.ssh.max_keys")
    );
    write_atomic(&dir.join(u.file()), &body, 0o644)?;
    ensure!(
        read_managed(dir, u, uid)?.1 == digest(&body),
        crate::language::Msg("server.ssh.key_write")
    );
    Ok(())
}

struct Review<'a> {
    user: &'a User,
    recovery: &'a User,
    settings: &'a Policy,
    recovery_settings: &'a Policy,
    existing: &'a [Fingerprint],
    backup: &'a [Fingerprint],
    stamp: &'a str,
}
fn prepared(request: &Value, now: i64) -> Result<i64> {
    let at = match request.get("prepared") {
        Some(value) => value
            .as_i64()
            .ok_or(crate::language::Msg("server.ssh.prepared"))?,
        None => now,
    };
    ensure!(
        at <= now && at > now - 900,
        crate::language::Msg("server.ssh.expired")
    );
    Ok(at)
}

fn confirm(request: &Value, proof: &Value) -> Result<()> {
    ensure!(
        request["confirm"] == true
            && request["verified_access"] == true
            && request["prepared"] == proof["prepared"]
            && request["plan"] == proof["plan"],
        crate::language::Msg("server.ssh.recovery_preview")
    );
    if proof["permanent"] == true && proof["action"] != "revoke" {
        ensure!(
            request["confirm_permanent"] == true,
            crate::language::Msg("server.ssh.permanent")
        );
    }
    Ok(())
}

impl Review<'_> {
    fn recovery_keys(&self, exclude: &str) -> Result<BTreeSet<&str>> {
        let keys = self
            .backup
            .iter()
            .filter(|v| {
                v.plain
                    && v.fingerprint != exclude
                    && self.recovery_settings.recovery.accepts(&v.algorithm)
            })
            .map(|k| k.fingerprint.as_str())
            .collect::<BTreeSet<_>>();
        ensure!(
            self.recovery_settings.enabled && !keys.is_empty(),
            crate::language::Msg("server.ssh.recovery_key")
        );
        Ok(keys)
    }

    async fn review(&self, request: &Value, rows: &mut Vec<Entry>) -> Result<Value> {
        let now = now();
        ensure!(
            [
                "sources",
                "name",
                "expires",
                "permanent",
                "confirm_permanent",
                "replaces",
                "assignment"
            ]
            .iter()
            .all(|k| request.get(*k).is_none()),
            crate::language::Msg("server.ssh.named")
        );
        ensure!(
            self.user.eligible()
                && (self.settings.managed
                    || (request["action"] == "revoke" && self.settings.revocable)),
            crate::language::Msg("server.ssh.temporary")
        );
        let account = &self.recovery.user;
        let action = text(request, "action")?;
        let at = prepared(request, now)?;
        let (fingerprint, expires) = match action {
            "grant" => {
                let minutes = request["minutes"]
                    .as_i64()
                    .ok_or(crate::language::Msg("server.ssh.duration"))?;
                ensure!(
                    (15..=1440).contains(&minutes),
                    crate::language::Msg("server.ssh.duration_range")
                );
                let key = public(text(request, "key")?)?;
                let valid = valid_keys(&format!("{}\n", key.normalized)).await?;
                ensure!(
                    valid.contains(&key.fingerprint),
                    crate::language::Msg("server.ssh.rsa")
                );
                let fingerprint = key.fingerprint.clone();
                ensure!(
                    !self.existing.iter().any(|k| k.fingerprint == fingerprint),
                    crate::language::Msg("server.ssh.exists")
                );
                rows.retain(|e| e.managed.is_some() || !e.expired(now));
                ensure!(
                    rows.len() < 128,
                    crate::language::Msg("server.ssh.temp_limit")
                );
                ensure!(
                    !rows.iter().any(|e| e.key.fingerprint == fingerprint),
                    crate::language::Msg("server.ssh.allowed")
                );
                let expires = at + minutes * 60;
                ensure!(
                    expires >= now + 60,
                    crate::language::Msg("server.ssh.near_expiry")
                );
                rows.push(Entry {
                    key,
                    id: Uuid::new_v4(),
                    expires,
                    managed: None,
                });
                (fingerprint, expires)
            }
            "revoke" => {
                let id = Uuid::parse_str(text(request, "id")?)?;
                let pos = rows
                    .iter()
                    .position(|v| v.id == id && v.managed.is_none())
                    .ok_or(crate::language::Msg("server.ssh.grant_missing"))?;
                let removed = rows.remove(pos);
                (removed.key.fingerprint, removed.expires)
            }
            _ => bail!(crate::language::Msg("server.ssh.grant_action")),
        };
        let recovery_keys = self.recovery_keys(&fingerprint)?;
        let hash = digest(serde_json::to_vec(&(
            action,
            &self.user.user,
            self.user.uid,
            &self.user.home,
            &self.user.shell,
            &self.settings.paths,
            &self.settings.stamp,
            &self.recovery_settings.stamp,
            fingerprint.as_str(),
            at,
            expires,
            field(request, "id"),
            account,
            self.recovery.uid,
            recovery_keys,
            self.stamp,
        ))?);
        Ok(
            json!({"plan":hash,"user":self.user.user,"uid":self.user.uid,"recovery":account,"prepared":at,"expires":expires,"action":action,"fingerprint":fingerprint}),
        )
    }
}

fn sessions(raw: &str) -> Vec<Value> {
    raw.lines()
        .take(256)
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            let login = words.next()?;
            let tty = words.next()?;
            let date = words.next()?;
            let time = words.next()?;
            if !valid_login(login) || tty.len() > 64 || date.len() != 10 || time.len() < 5 {
                return None;
            }
            let peer = words.next().and_then(|v| {
                v.trim_start_matches('(')
                    .trim_end_matches(')')
                    .parse::<std::net::IpAddr>()
                    .ok()
            });
            Some(json!({"user":login,"tty":tty,"time":format!("{date} {time}"),"ip":peer}))
        })
        .collect()
}
pub(crate) async fn logged_in(timeout_secs: u64) -> Option<Vec<Value>> {
    let bytes = output(&mut program("/usr/bin/who"), timeout_secs, 128 * 1024)
        .await
        .ok()?;
    Some(sessions(std::str::from_utf8(&bytes).ok()?))
}
async fn history(user: &str) -> Option<Vec<Value>> {
    let bytes = broker::ssh_journal(240, "-24h", "MESSAGE", 4, 1024 * 1024)
        .await
        .ok()?;
    Some(
        bytes
            .split(|c| *c == b'\n')
            .filter_map(|line| broker::security_event("ssh", line))
            .filter(|v| v["login"] == user)
            .map(|v| json!({"ts":v["ts"],"ip":v["ip"],"outcome":v["outcome"],"method":v["method"],"labels":{"method":v["labels"]["method"]}}))
            .take(24)
            .collect(),
    )
}

fn changes(op: &str) -> bool {
    matches!(
        op,
        "ssh-apply" | "ssh-key-apply" | "ssh-session-apply" | "ssh-protection-apply"
    )
}

pub async fn executor(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let _hold = if changes(op) {
        Some(runtime::lock(root)?)
    } else {
        None
    };
    if op.starts_with("ssh-protection") {
        return crate::ssh_protection::executor(root, op, data).await;
    }
    let raw = runtime::read_limited(Path::new("/etc/passwd"), 1024 * 1024)?;
    let list = users(std::str::from_utf8(&raw)?);
    let managed = Path::new(DIR);
    if op == "ssh-users" {
        let (settings, sessions) = tokio::join!(inspect_policy(None), logged_in(3));
        let groups = runtime::read_limited(Path::new("/etc/group"), 1024 * 1024).ok();
        let names = settings.recovery.candidates(
            &list,
            groups.as_deref().and_then(|b| std::str::from_utf8(b).ok()),
        );
        let mut rows = Vec::new();
        for user in list.iter().take(2048) {
            let mut item = json!(user);
            item["managed"] = json!(settings.managed && user.eligible());
            item["recovery"] = json!(settings.enabled && names.contains(user.user.as_str()));
            rows.push(item);
        }
        let ready = rows.iter().any(|v| v["managed"] == true);
        return Ok(
            json!({"users":rows,"managed":ready,"reason":settings.reason.map(Msg::english).unwrap_or_default(),"labels":{"reason":settings.reason.map(Msg::presentation)},"sessions":sessions,"partial":list.len()>2048}),
        );
    }
    let u = find(&list, text(data, "user")?)?;
    let settings = inspect_policy(Some(u)).await;
    if matches!(op, "ssh-access" | "ssh-admin-access") {
        let (baseline, sessions, recent) =
            tokio::join!(fingerprints(u, &settings), logged_in(3), history(&u.user));
        let current = read_managed(managed, u, 0);
        let safe = u.eligible() && current.is_ok() && baseline.is_ok();
        let allowed = safe && settings.managed;
        let reason = if !u.eligible() {
            Some(Msg("server.ssh_check.eligible"))
        } else if !settings.managed {
            settings.reason
        } else if current.is_err() {
            Some(Msg("server.ssh_check.managed"))
        } else if baseline.is_err() {
            Some(Msg("server.ssh_check.fingerprint"))
        } else {
            None
        };
        let rows = current.ok().map(|(rows, _)| rows);
        let mut response = json!({"user":u.user,"uid":u.uid,"shell":u.shell,"login":u.login,"managed":allowed,"reason":reason.map(Msg::english).unwrap_or_default(),"labels":{"reason":reason.map(Msg::presentation)},
            "revocable":safe && settings.revocable,
            "original":baseline.ok(),"suggestion":if u.eligible() {settings.suggestion()}else{String::new()},
            "grants":rows.as_ref().map(|rows|rows.iter().filter(|row|row.managed.is_none()).map(Entry::summary).collect::<Vec<_>>()),
            "sessions":sessions.map(|v|v.into_iter().filter(|s|s["user"]==u.user).collect::<Vec<_>>()),"history":recent,"server_time":now()});
        if op == "ssh-admin-access" {
            response["terminal"] = json!(crate::linux_accounts::password::terminal_hint(
                &u.user, u.uid
            ));
            response["key_management"] = json!(allowed && settings.known_sources);
            response["key_revocable"] = json!(safe && settings.revocable && settings.known_sources);
            let key_reason = if allowed && !settings.known_sources {
                Some(Msg("server.ssh_check.extra"))
            } else {
                reason
            };
            response["key_reason"] = json!(key_reason.map(Msg::english).unwrap_or_default());
            response["labels"]["key_reason"] = json!(key_reason.map(Msg::presentation));
            response["keys"] = json!(rows.as_ref().map(|rows| {
                rows.iter()
                    .filter(|row| row.managed.is_some())
                    .map(Entry::summary)
                    .collect::<Vec<_>>()
            }));
            response["ssh_sessions"] = json!(ssh_sessions::list(u).await.ok());
        }
        return Ok(response);
    }
    ensure!(
        matches!(
            op,
            "ssh-plan"
                | "ssh-apply"
                | "ssh-key-plan"
                | "ssh-key-apply"
                | "ssh-session-plan"
                | "ssh-session-apply"
        ),
        crate::language::Msg("server.ssh.operation")
    );
    let session = matches!(op, "ssh-session-plan" | "ssh-session-apply");
    ensure!(
        u.eligible()
            && (session || settings.managed || (data["action"] == "revoke" && settings.revocable)),
        crate::language::Msg("server.ssh.regular")
    );
    let recovery = find(&list, text(data, "recovery")?)?;
    let prefs = if recovery.uid == u.uid {
        settings.clone()
    } else {
        policy(Some(recovery)).await?
    };
    // Ask NSS for the effective membership including the primary group.
    // Repeat on apply. The local directory used by the selector is only a hint.
    let groups = if prefs.recovery.uses_groups() {
        output(
            program("/usr/bin/id").args(["-Gnz", "--", &recovery.user]),
            4,
            65536,
        )
        .await
        .map_err(|error| crate::language::Msg("server.ssh.recovery_groups").because(error))?
    } else {
        Vec::new()
    };
    prefs.recovery.check(recovery, &groups)?;
    let backup = fingerprints(recovery, &prefs)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.recovery").because(error))?;
    let original = if session {
        Vec::new()
    } else if recovery.uid == u.uid {
        backup.clone()
    } else {
        fingerprints(u, &settings)
            .await
            .map_err(|error| crate::language::Msg("server.ssh.existing_keys").because(error))?
    };
    let (mut entries, stamp) = if session {
        (Vec::new(), String::new())
    } else {
        read_managed(managed, u, 0)?
    };
    let input = Review {
        user: u,
        recovery,
        settings: &settings,
        recovery_settings: &prefs,
        existing: &original,
        backup: &backup,
        stamp: &stamp,
    };
    if session {
        return ssh_sessions::execute(op, data, &input).await;
    }
    let (mut response, id) = if matches!(op, "ssh-key-plan" | "ssh-key-apply") {
        let (proof, id) = input.key_plan(data, &mut entries).await?;
        (proof, Some(id))
    } else {
        (input.review(data, &mut entries).await?, None)
    };
    if !changes(op) {
        return Ok(response);
    }
    confirm(data, &response)?;
    publish(managed, u, 0, &entries, &stamp)?;
    if let Some(id) = id {
        response["id"] = json!(id);
    }
    response["applied"] = json!(true);
    Ok(response)
}
pub async fn call(node: &Node, op: &str, data: Value) -> Result<Value> {
    let _guard = node
        .checks
        .try_acquire()
        .map_err(|error| crate::language::Msg("server.ssh.await_check").because(error))?;
    let _hold = if changes(op) {
        Some(node.write_slot().await?)
    } else {
        None
    };
    let mut reply = node
        .broker
        .run(Task::SshAccess {
            action: op.into(),
            data,
        })
        .await?;
    if op == "ssh-apply" {
        let key = if reply["action"] == "grant" {
            "server.ssh_event.temporary"
        } else {
            "server.ssh_event.withdraw"
        };
        let target = format!("ssh:{}", text(&reply, "user")?);
        let expires = reply["expires"]
            .as_i64()
            .ok_or(Msg("server.ssh.unknown_expiry"))?;
        time::OffsetDateTime::from_unix_timestamp(expires)?;
        let message = Text {
            key,
            args: json!({"user":field(&reply,"user"),"fingerprint":field(&reply,"fingerprint"),
                                    "time":crate::ssh_admin::stamp(expires)}),
        };
        node.db
            .record_text("ssh-access", Some((&target, "owner", "done")), message)
            .await?;
    }
    if op == "ssh-protection-apply" {
        let label = match field(&reply, "action") {
            "ban" => Msg("server.ssh_event.ban"),
            "unban" => Msg("server.ssh_event.unban"),
            "sync-port" => Msg("server.ssh_event.sync_port"),
            _ => Msg("server.ssh_event.rule"),
        };
        node.db
            .record_text("ssh-admin", Some(("ssh:server", "owner", "done")), label)
            .await?;
    }
    if matches!(op, "ssh-key-apply" | "ssh-session-apply") {
        let user = text(&reply, "user")?;
        let target = format!("ssh:{user}");
        let message = if op == "ssh-session-apply" {
            Text {
                key: "server.ssh_event.session",
                args: json!({"user":user,"session":text(&reply,"session")?}),
            }
        } else {
            let key = match field(&reply, "action") {
                "rotate" => "server.ssh_event.rotate",
                "revoke" => "server.ssh_event.revoke",
                _ if reply["permanent"] == true => "server.ssh_event.permanent",
                _ => "server.ssh_event.dated",
            };
            Text {
                key,
                args: json!({"user":user,"fingerprint":text(&reply,"fingerprint")?}),
            }
        };
        node.db
            .record_text("ssh-admin", Some((&target, "owner", "done")), message)
            .await?;
    }
    if matches!(op, "ssh-access" | "ssh-admin-access") {
        reply["audit"] = json!(
            node.db
                .event_list(
                    Some("ssh-access".into()),
                    Some(format!("ssh:{}", text(&reply, "user")?)),
                    24,
                    None
                )
                .await?
        );
        if op == "ssh-admin-access" {
            reply["admin_audit"] = json!(
                node.db
                    .event_list(
                        Some("ssh-admin".into()),
                        Some(format!("ssh:{}", text(&reply, "user")?)),
                        24,
                        None
                    )
                    .await?
            );
        }
    }
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn test_key() -> String {
        let public = ed25519_dalek::SigningKey::from_bytes(&rand::random()).verifying_key();
        let mut bytes = Vec::new();
        bytes.extend(11u32.to_be_bytes());
        bytes.extend(b"ssh-ed25519");
        bytes.extend(32u32.to_be_bytes());
        bytes.extend(public.as_bytes());
        format!("ssh-ed25519 {} ephemeral@fixture", STANDARD.encode(bytes))
    }
    #[test]
    fn only_regular_accounts_and_opted_in_public_key_sources_are_writable() -> Result<()> {
        let list = users(
            "root:x:0:0::/root:/bin/bash\narivo:x:100:100::/var/lib/arivo:/usr/sbin/nologin\nworker:x:1010:1010::/home/worker:/bin/bash\n../bad:x:1234:1234::/tmp:/bin/sh",
        );
        assert_eq!(list.len(), 3);
        let user = find(&list, "worker")?;
        assert!(user.eligible());
        assert!(!find(&list, "root")?.eligible() && !find(&list, "arivo")?.login);
        let default = "pubkeyauthentication yes\nauthorizedkeysfile .ssh/authorized_keys .ssh/authorized_keys2";
        let supported = format!("{default} {SOURCE}");
        let old = Policy::from_effective(&supported, Some(user), (9, 0));
        assert!(old.revocable && !old.managed && old.reason.map(|v| v.0) == Some(UTC_REQUIRED.0));
        assert!(Policy::from_effective(&supported, Some(user), (9, 1)).managed);
        assert!(!Policy::from_effective(&supported, Some(user), (8, 9)).managed);
        let draft = Policy::from_effective(default, Some(user), (9, 0));
        assert_eq!(draft.reason.map(|v| v.0), Some(UTC_REQUIRED.0));
        assert!(draft.suggestion().is_empty());
        let legacy = Policy::from_effective(default, Some(user), (9, 1));
        assert!(!legacy.managed);
        assert_eq!(
            legacy.suggestion(),
            format!("AuthorizedKeysFile .ssh/authorized_keys .ssh/authorized_keys2 {SOURCE}")
        );
        assert!(Policy::from_effective(&supported, Some(user), (10, 0)).managed);
        let current =
            format!("PubkeyAuthentication yes\nAuthorizedKeysFile .ssh/authorized_keys {SOURCE}");
        let verified = Policy::from_effective(&current, Some(user), (10, 5));
        assert!(verified.managed && verified.known_sources);
        assert_eq!(verified.paths[1], SOURCE);
        assert_eq!(verified.stamp, digest(&current));
        assert!(
            !Policy::from_effective(&current.replace("/etc/", "/ETC/"), Some(user), (10, 5))
                .managed
        );
        assert!(!Policy::from_effective(&supported, Some(user), (0, 0)).managed);
        assert!(
            !Policy::from_effective(
                &format!("pubkeyauthentication yes\nauthorizedkeysfile {SOURCE}"),
                Some(user),
                (9, 1)
            )
            .managed
        );
        assert!(
            !Policy::from_effective(&supported.replace("yes", "no"), Some(user), (9, 1)).managed
        );
        let sessions =
            sessions("worker pts/0 2026-03-01 09:00 (192.0.2.1)\nroot tty1 2026-03-01 09:02\n");
        assert_eq!(sessions[0]["ip"], "192.0.2.1");
        assert!(sessions[1]["ip"].is_null());
        Ok(())
    }

    #[tokio::test]
    async fn private_keys_options_and_symlinks_are_refused_even_inside_homes() -> Result<()> {
        let home = tempfile::tempdir()?;
        let uid = home.path().metadata()?.uid();
        let key = test_key();
        let fp = public(&key)?.fingerprint;
        for rejected in [
            format!("{key}\n{key}"),
            format!("command=\"id\" {key}"),
            "-----BEGIN OPENSSH PRIVATE KEY-----".into(),
            "ssh-ed25519 c3RyaW5n".into(),
            key.replace("ssh-ed25519", "ssh-rsa"),
        ] {
            assert!(public(&rejected).is_err());
        }
        assert!(read_public("../wrong").await.is_err());
        assert!(original(home.path(), uid).await?.is_empty());
        let dot = home.path().join(".ssh");
        fs::create_dir(&dot)?;
        let file = dot.join("authorized_keys");
        let body = format!("# unused\n{key}\ncommand=\"echo test\" {key}\n");
        fs::write(&file, &body)?;
        let data = original(home.path(), uid).await?;
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].fingerprint, fp);
        assert!(data[0].plain && !data[1].plain);
        assert!(!serde_json::to_string(&data)?.contains("ephemeral@fixture"));
        assert_eq!(fs::read_to_string(&file)?, body);
        std::os::unix::fs::symlink(&file, dot.join("authorized_keys2"))?;
        assert!(original(home.path(), uid).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn managed_access_has_native_utc_expiry_fresh_plan_and_a_distinct_recovery_method()
    -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let uid = tmp.path().metadata()?.uid();
        let dir = tmp.path().join("arivo-keys");
        let users = users("worker:x:1001:1001::/home/worker:/bin/bash");
        let worker = &users[0];
        let backup_key = public(&test_key())?;
        let rescue = [Fingerprint {
            fingerprint: backup_key.fingerprint.clone(),
            algorithm: "ssh-ed25519".into(),
            source: LEGACY[0].into(),
            plain: true,
        }];
        let options = Policy::from_effective(
            &format!(
                "pubkeyauthentication yes\npubkeyacceptedalgorithms ssh-ed25519\nauthorizedkeysfile .ssh/authorized_keys {SOURCE}"
            ),
            Some(worker),
            (9, 1),
        );
        let (mut rows, stamp) = read_managed(&dir, worker, uid)?;
        let input = Review {
            user: worker,
            recovery: worker,
            settings: &options,
            recovery_settings: &options,
            existing: &rescue,
            backup: &rescue,
            stamp: &stamp,
        };
        let now = now();
        let req = json!({"action":"grant","prepared":now,"key":test_key(),"minutes":120});
        let mut bad = req.clone();
        bad["minutes"] = json!(0);
        assert!(input.review(&bad, &mut rows).await.is_err());
        bad["minutes"] = json!(1441);
        assert!(input.review(&bad, &mut rows).await.is_err());
        bad["minutes"] = json!(15);
        bad["key"] = json!(backup_key.normalized);
        assert!(input.review(&bad, &mut rows).await.is_err());
        bad = req.clone();
        bad["prepared"] = json!(now - 901);
        assert!(input.review(&bad, &mut rows).await.is_err());
        let no_backup = Review {
            backup: &[],
            ..input
        };
        assert!(no_backup.review(&req, &mut Vec::new()).await.is_err());
        let preview = input.review(&req, &mut rows).await?;
        assert_eq!(preview["expires"], now + 7200);
        assert_eq!(
            input.review(&req, &mut Vec::new()).await?["plan"],
            preview["plan"]
        );
        assert!(input.review(&req, &mut rows).await.is_err());
        assert!(!dir.exists());
        let key = rows[0].line()?;
        assert!(key.starts_with("restrict,pty,expiry-time=\"") && key.contains("Z\" ssh-ed25519 "));
        assert!(!key.contains("ephemeral"));
        let mut revoked = rows[0].clone();
        revoked.expires = 1704067200;
        assert!(revoked.line()?.contains("20240101000000Z"));
        assert_eq!(revoked.summary()["expired"], true);
        publish(&dir, worker, uid, &rows, &stamp)?;
        assert!(publish(&dir, worker, uid, &[], &stamp).is_err());
        let (mut loaded, new_stamp) = read_managed(&dir, worker, uid)?;
        assert_eq!(rows[0].line()?, loaded[0].line()?);
        let fresh = Review {
            stamp: &new_stamp,
            ..input
        };
        let second = json!({"action":"grant","prepared":now,"key":test_key(),"minutes":60});
        fresh.review(&second, &mut loaded).await?;
        let keep = loaded[1].line()?;
        let revoke = json!({"action":"revoke","id":loaded[0].id,"prepared":now});
        assert!(
            no_backup
                .review(&revoke, &mut loaded.clone())
                .await
                .is_err()
        );
        fresh.review(&revoke, &mut loaded).await?;
        assert_eq!(loaded.len(), 1);
        publish(&dir, worker, uid, &loaded, &new_stamp)?;
        assert_eq!(fs::read_to_string(dir.join(worker.file()))?, keep);
        let foreign = test_key();
        fs::write(dir.join(worker.file()), &foreign)?;
        assert!(read_managed(&dir, worker, uid).is_err());
        assert!(publish(&dir, worker, uid, &[], &new_stamp).is_err());
        assert_eq!(fs::read_to_string(dir.join(worker.file()))?, foreign);
        Ok(())
    }
}
