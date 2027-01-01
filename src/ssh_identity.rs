//! Hub-only SSH identity directory. A profile holds public keys, never
//! authority on a node. An invitation accepts one public key for later review.
use crate::{
    auth::Grant,
    language::{Msg, Text},
    now,
    store::{Store, get, put},
    util::{digest, field, random_token, secure_eq, text},
};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

#[path = "ssh_identity_assignment.rs"]
mod assignment;
pub(crate) use assignment::{finish, prepare, review};

const INVALID: crate::language::Msg = crate::language::Msg("server.ssh.invalid_invite");
const MISSING: crate::language::Msg = crate::language::Msg("server.ssh.missing");
const SESSION: crate::language::Msg = crate::language::Msg("server.ssh.new_session");

#[derive(Clone, Serialize, Deserialize)]
struct Identity {
    id: Uuid,
    member: Option<Uuid>,
    login: String,
    name: String,
    key: String,
    fingerprint: String,
    created: i64,
    invitation: Option<Invitation>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Invitation {
    node: String,
    user: String,
    digest: Option<String>,
    deadline: i64,
}

impl Identity {
    fn public(&self) -> Value {
        let mut row = json!({"id":self.id,"name":self.name,"fingerprint":self.fingerprint,
            "created":self.created,"login":self.login,"member":self.member,"invited":self.invitation.is_some()});
        if let Some(i) = &self.invitation {
            row["node"] = json!(i.node);
            row["user"] = json!(i.user);
            row["deadline"] = json!(i.deadline);
            row["submitted"] = json!(i.digest.is_none());
        }
        row
    }
    fn usable(&mut self, db: &Connection, node: &str, user: &str) -> Result<bool> {
        if let Some(i) = &self.invitation {
            return Ok(i.digest.is_none()
                && !self.key.is_empty()
                && i.node == node
                && i.user == user
                && i.deadline > now());
        }
        refresh_login(db, self.member, &mut self.login)
    }
}

// Members can change their login. Display and persist the current name while
// keeping the UUID as the only link. A removed member's grants stay auditable.
fn refresh_login(db: &Connection, member: Option<Uuid>, login: &mut String) -> Result<bool> {
    let Some(id) = member else { return Ok(true) };
    let current = db
        .query_row(
            "SELECT json_extract(v,'$.name') FROM kv WHERE k=?1 AND json_extract(v,'$.id')=?2
             AND json_type(v,'$.password')='text'",
            params![format!("member:{id}"), id.to_string()],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    if let Some(name) = current {
        *login = name;
        Ok(true)
    } else {
        Ok(false)
    }
}

fn node_available(db: &Connection, node: &str) -> Result<bool> {
    if node == "local" {
        return Ok(true);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv WHERE k=?1 AND json_extract(v,'$.id')=?2)",
        params![format!("device:{node}"), node],
        |r| r.get(0),
    )?)
}

fn rows<T: DeserializeOwned>(db: &Connection, pattern: &str) -> Result<Vec<T>> {
    let mut statement = db.prepare("SELECT v FROM kv WHERE k GLOB ?1 ORDER BY k")?;
    statement
        .query_map([pattern], |r| r.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect()
}

fn check_user(user: &str) -> Result<()> {
    ensure!(
        !user.is_empty()
            && user.len() <= 64
            && !user.starts_with('-')
            && !matches!(user, "." | ".." | "root" | "arivo" | "nobody")
            && !user.starts_with("arivo-")
            && user
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
        crate::language::Msg("server.ssh.identity")
    );
    Ok(())
}

fn label(name: &str) -> Result<String> {
    let name = name.trim();
    ensure!(
        (1..=64).contains(&name.chars().count())
            && name.chars().any(|c| c.is_alphanumeric())
            && !name.to_ascii_uppercase().contains("PRIVATE KEY")
            && !name.contains("-----BEGIN")
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || " ._@+-()#".contains(c)),
        crate::language::Msg("server.ssh.name")
    );
    Ok(name.into())
}

// The panel can run without OpenSSH tools. Strictly consume all SSH wire
// fields before saving a public identity. The executor checks it again with
// ssh-keygen, alongside the exact Linux account and restrictions.
fn public_key(raw: &str) -> Result<(String, String)> {
    const BAD: crate::language::Msg = crate::language::Msg("server.ssh.public_file");
    fn part<'a>(input: &mut &'a [u8]) -> Result<&'a [u8]> {
        let (size, tail) = input.split_at_checked(4).ok_or(BAD)?;
        let (value, rest) = tail
            .split_at_checked(u32::from_be_bytes(size.try_into()?) as usize)
            .ok_or(BAD)?;
        *input = rest;
        Ok(value)
    }
    let (key, fingerprint) = crate::ssh_access::normalized_public(raw)?;
    let (alg, encoded) = key.split_once(' ').ok_or(BAD)?;
    let decoded = STANDARD.decode(encoded)?;
    let mut input = decoded.as_slice();
    ensure!(part(&mut input)? == alg.as_bytes(), BAD);
    match alg {
        "ssh-ed25519" | "sk-ssh-ed25519@openssh.com" => {
            let bytes = part(&mut input)?;
            ensure!(bytes.len() == 32, BAD);
            ed25519_dalek::VerifyingKey::from_bytes(bytes.try_into()?)
                .map_err(|error| BAD.because(error))?;
        }
        "ssh-rsa" => {
            let exponent = part(&mut input)?;
            let modulus = part(&mut input)?;
            ensure!(
                !exponent.is_empty()
                    && exponent.len() <= 8
                    && exponent[0] < 128
                    && exponent.last().is_some_and(|n| n % 2 == 1)
                    && exponent != [1]
                    && (257..=1025).contains(&modulus.len())
                    && modulus[0] == 0
                    && modulus[1] >= 128,
                crate::language::Msg("server.ssh.identity_rsa")
            );
        }
        _ => {
            let (curve, size) = match alg {
                "ecdsa-sha2-nistp256" | "sk-ecdsa-sha2-nistp256@openssh.com" => ("nistp256", 65),
                "ecdsa-sha2-nistp384" => ("nistp384", 97),
                "ecdsa-sha2-nistp521" => ("nistp521", 133),
                _ => bail!(BAD),
            };
            ensure!(part(&mut input)? == curve.as_bytes(), BAD);
            let point = part(&mut input)?;
            ensure!(point.len() == size && point[0] == 4, BAD);
        }
    }
    if alg.starts_with("sk-") {
        let app = part(&mut input)?;
        ensure!(
            app.starts_with(b"ssh:") && app.len() <= 255 && app.iter().all(u8::is_ascii_graphic),
            BAD
        );
    }
    ensure!(input.is_empty(), BAD);
    Ok((key, fingerprint))
}

fn event(db: &Connection, kind: &str, node: &str, login: &str, message: Text) -> Result<()> {
    db.execute(
        "INSERT INTO events(ts,kind,message,target,actor,outcome,login,method)
        VALUES(?1,?2,?3,?4,'ssh-identity','done',?5,'SSH')",
        params![now(), kind, message.english(), node, login],
    )?;
    db.execute(
        "INSERT INTO event_text(event_id,meta) VALUES(last_insert_rowid(),?1)",
        [json!({"presentation":message}).to_string()],
    )?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case", deny_unknown_fields)]
enum Request {
    List,
    Save {
        name: String,
        key: String,
        fingerprint: String,
    },
    Remove {
        id: Uuid,
        fingerprint: String,
    },
    Options {
        node: String,
        user: String,
        previous: Option<Uuid>,
    },
    Assignments,
    Invite {
        node: String,
        user: String,
        name: String,
    },
    Invitations,
    Cancel {
        id: Uuid,
    },
}

fn authorize_session(db: &Connection, g: &Grant, owner: bool) -> Result<()> {
    ensure!(
        g.origin.starts_with("https://") && !*g.revoked.borrow() && g.expires > now(),
        SESSION
    );
    if let Some(id) = g.member {
        let authorized: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv WHERE k=?1 AND json_extract(v,'$.id')=?2
             AND json_type(v,'$.password')='text' AND json_extract(v,'$.name')=?3
             AND (?4=0 OR json_extract(v,'$.role')='owner'))",
            params![format!("member:{id}"), id.to_string(), g.owner, owner],
            |r| r.get(0),
        )?;
        ensure!(authorized, SESSION);
    }
    Ok(())
}

pub(crate) async fn panel(store: &Store, grant: &Grant, owner: bool, data: Value) -> Result<Value> {
    let request: Request = serde_json::from_value(data)
        .map_err(|error| crate::language::Msg("server.ssh.profile").because(error))?;
    ensure!(
        owner
            || matches!(
                request,
                Request::List | Request::Save { .. } | Request::Remove { .. }
            ),
        crate::language::Msg("server.ssh.owner")
    );
    let g = grant.clone();
    store
        .run(move |db| {
            let tx = db.transaction()?;
            authorize_session(&tx, &g, owner)?;
            tx.execute(
                "DELETE FROM kv WHERE k GLOB 'ssh-identity:*'
                 AND json_extract(v,'$.invitation.deadline')<=?1",
                [now()],
            )?;
            let result = directory(&tx, &g, request)?;
            tx.commit()?;
            Ok(result)
        })
        .await
}

fn directory(db: &Connection, g: &Grant, request: Request) -> Result<Value> {
    let owned = |row: &Identity| row.invitation.is_none() && row.member == g.member;
    let identities = || rows::<Identity>(db, "ssh-identity:*");
    match request {
        Request::List => {
            let keys = identities()?
                .into_iter()
                .filter(&owned)
                .map(|mut row| {
                    row.login.clone_from(&g.owner);
                    row.public()
                })
                .collect::<Vec<_>>();
            let mut list = assignment::list(db, Some(g))?;
            list["keys"] = Value::Array(keys);
            Ok(list)
        }
        Request::Save {
            name,
            key,
            fingerprint,
        } => {
            let name = label(&name)?;
            let (key, actual) = public_key(&key)?;
            ensure!(
                fingerprint == actual,
                crate::language::Msg("server.ssh.fingerprint")
            );
            let entries = identities()?;
            ensure!(
                entries.iter().filter(|row| owned(row)).count() < 16,
                crate::language::Msg("server.ssh.profile_max")
            );
            ensure!(
                !entries
                    .iter()
                    .any(|r| owned(r) && (r.fingerprint == actual || r.name == name)),
                crate::language::Msg("server.ssh.duplicate_key")
            );
            let row = Identity {
                id: Uuid::new_v4(),
                member: g.member,
                login: g.owner.clone(),
                name,
                key,
                fingerprint: actual,
                created: now(),
                invitation: None,
            };
            put(db, &format!("ssh-identity:{}", row.id), &row)?;
            event(
                db,
                "security",
                "local",
                &g.owner,
                Text {
                    key: "server.ssh_event.added",
                    args: json!({"fingerprint":row.fingerprint}),
                },
            )?;
            Ok(row.public())
        }
        Request::Remove { id, fingerprint } => {
            let k = format!("ssh-identity:{id}");
            let entry = get::<Identity>(db, &k)?
                .filter(|r| owned(r) && r.fingerprint == fingerprint)
                .ok_or(MISSING)?;
            db.execute("DELETE FROM kv WHERE k=?1", [k])?;
            event(
                db,
                "security",
                "local",
                &g.owner,
                Text {
                    key: "server.ssh_event.removed",
                    args: json!({"fingerprint":entry.fingerprint}),
                },
            )?;
            Ok(json!({"removed":true}))
        }
        Request::Options {
            node,
            user,
            previous,
        } => {
            ensure!(
                node_available(db, &node)?,
                crate::language::Msg("server.ssh.disconnected")
            );
            assignment::options(db, &node, &user, previous, identities()?)
        }
        Request::Assignments => assignment::list(db, None),
        Request::Invitations => {
            let pending = identities()?
                .into_iter()
                .filter(|r| r.invitation.is_some())
                .map(|r| r.public())
                .collect::<Vec<_>>();
            Ok(
                json!({"invitations":pending,"pending_invites":assignment::pending_rows(db,None,true)?}),
            )
        }
        Request::Invite { node, user, name } => {
            check_user(&user)?;
            ensure!(
                node_available(db, &node)?,
                crate::language::Msg("server.ssh.disconnected")
            );
            ensure!(
                identities()?
                    .iter()
                    .filter(|r| r.invitation.is_some())
                    .count()
                    < 64,
                crate::language::Msg("server.ssh.invites")
            );
            let id = Uuid::new_v4();
            let token = format!("{}.{}", id.simple(), random_token(32));
            let entry = Identity {
                id,
                member: None,
                login: Msg("server.ssh_event.invited").english(),
                name: label(&name)?,
                key: String::new(),
                fingerprint: String::new(),
                created: now(),
                invitation: Some(Invitation {
                    node: node.clone(),
                    user: user.clone(),
                    digest: Some(digest(&token)),
                    deadline: now() + 900,
                }),
            };
            put(db, &format!("ssh-identity:{id}"), &entry)?;
            event(
                db,
                "security",
                &node,
                &g.owner,
                Text {
                    key: "server.ssh_event.requested",
                    args: json!({"user":user}),
                },
            )?;
            let mut response = entry.public();
            response["token"] = json!(token);
            Ok(response)
        }
        Request::Cancel { id } => {
            let k = format!("ssh-identity:{id}");
            let target = get::<Identity>(db, &k)?
                .and_then(|v| v.invitation)
                .ok_or(INVALID)?;
            db.execute("DELETE FROM kv WHERE k=?1", [k])?;
            event(
                db,
                "security",
                &target.node,
                &g.owner,
                Text {
                    key: "server.ssh_event.cancelled",
                    args: json!({"user":target.user}),
                },
            )?;
            Ok(json!({"cancelled":true}))
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Offer {
    action: String,
    token: String,
    key: Option<String>,
    fingerprint: Option<String>,
}

pub(crate) async fn offer(store: &Store, data: Value) -> Result<Value> {
    let form: Offer = serde_json::from_value(data).map_err(|error| INVALID.because(error))?;
    let (id, secret) = form.token.split_once('.').ok_or(INVALID)?;
    ensure!(id.len() == 32 && secret.len() == 43, INVALID);
    let id = Uuid::parse_str(id).map_err(|error| INVALID.because(error))?;
    store
        .run(move |db| {
            let tx = db.transaction()?;
            let k = format!("ssh-identity:{id}");
            let mut entry = get::<Identity>(&tx, &k)?.ok_or(INVALID)?;
            let invitation = entry.invitation.as_mut().ok_or(INVALID)?;
            ensure!(
                invitation.deadline > now()
                    && invitation
                        .digest
                        .as_ref()
                        .is_some_and(|saved| secure_eq(saved, &digest(&form.token)))
                    && node_available(&tx, &invitation.node)?,
                INVALID
            );
            if form.action == "inspect" && form.key.is_none() && form.fingerprint.is_none() {
                return Ok(json!({"user":invitation.user,"deadline":invitation.deadline}));
            }
            ensure!(form.action == "submit", INVALID);
            let (key, fingerprint) = public_key(form.key.as_deref().ok_or(INVALID)?)?;
            ensure!(
                form.fingerprint.as_ref() == Some(&fingerprint),
                crate::language::Msg("server.ssh.fingerprint")
            );
            invitation.digest = None;
            entry.key = key;
            entry.fingerprint = fingerprint.clone();
            event(
                &tx,
                "alert",
                &invitation.node,
                &Msg("server.ssh_event.invited").english(),
                Text {
                    key: "server.ssh_event.offered",
                    args: json!({"user":invitation.user,"fingerprint":fingerprint}),
                },
            )?;
            put(&tx, &k, &entry)?;
            tx.commit()?;
            Ok(json!({"submitted":true,"fingerprint":fingerprint}))
        })
        .await
}

#[cfg(test)]
#[path = "../tests/cases/ssh_identity.rs"]
mod tests;
