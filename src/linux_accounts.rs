//! Local Linux principals are independent of Arivo logins. Only the broker
//! can read system account metadata or run a fixed shadow-utils operation.
use crate::{
    broker::{Task, output, program},
    language::{Msg, Text},
    node::Node,
    now, runtime,
    util::{digest, field, text, write_atomic},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

#[path = "linux_directory.rs"]
mod directory;
#[path = "linux_password.rs"]
pub(crate) mod password;
#[path = "linux_plan.rs"]
mod plan;

const HOMES: &str = "/var/lib/arivo-users";
const REGISTRY: &str = ".accounts.json";
const EMPTY_SKEL: &str = ".empty-skel";
const NO_SHELL: &str = "/usr/sbin/nologin";
const SHELL: &str = "/bin/bash";
const USERS: &str = "/etc/passwd";
const GROUPS: &str = "/etc/group";
const UNMANAGED: crate::language::Msg = crate::language::Msg("server.ssh.unmanaged");
const DRIFT: crate::language::Msg = crate::language::Msg("server.ssh.linux_drift");
const BLOCKED: crate::language::Msg = crate::language::Msg("server.ssh.protected_account");

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct User {
    user: String,
    uid: u32,
    gid: u32,
    label: String,
    home: PathBuf,
    shell: String,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Group {
    group: String,
    gid: u32,
    members: BTreeSet<String>,
}

// Kept outside the panel's data directory. Numeric IDs, renamed groups
// and user names are never recycled, including after an interrupted command.
#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
struct Registry {
    users: BTreeMap<String, User>,
    groups: BTreeMap<String, Group>,
    names: BTreeSet<String>,
    // Only the verified deletion of an empty managed group can mark a name
    // for a new group. A legacy name alone cannot prove what was deleted.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    removed_groups: BTreeMap<String, u32>,
    // Only the expected state is recorded. Passwords and verifiers stay in Linux.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    password_set: BTreeSet<String>,
    last_uid: u32,
    last_gid: u32,
}

#[derive(Default)]
struct Live {
    users: Vec<User>,
    groups: Vec<Group>,
    passwords: BTreeMap<String, String>,
    sessions: Option<Vec<Value>>,
    busy_users: BTreeSet<u32>,
    busy_groups: BTreeSet<u32>,
    // Each directory belongs to its original account. Do not follow links.
    homes: BTreeMap<String, (u32, u64, u64)>,
    occupied: BTreeSet<String>,
    keys: BTreeSet<String>,
    protected: BTreeSet<String>,
    uid_bounds: (u32, u32),
    gid_bounds: (u32, u32),
    stamp: String,
    unavailable: Option<Text>,
}

// Linux postcondition checks can wrap an existing machine-readable
// recovery hint. Retain its downcast path while keeping the outer public
// failure generic. Never replace a specific hint with one from display text.
fn check_failure(error: anyhow::Error, message: Msg) -> anyhow::Error {
    if crate::problem::code(&error).is_empty() {
        message.because(error)
    } else {
        error.context(message)
    }
}

impl Live {
    fn ensure_available(&self) -> Result<()> {
        if let Some(message) = &self.unavailable {
            bail!(message.clone());
        }
        Ok(())
    }
}

pub(crate) fn home(name: &str) -> PathBuf {
    Path::new(HOMES).join(name)
}

fn check_root(path: &Path) -> Result<()> {
    let dir = fs::symlink_metadata(path)?;
    ensure!(
        dir.is_dir() && dir.uid() == 0 && dir.mode() & 0o022 == 0 && path.canonicalize()? == path,
        crate::language::Msg("server.ssh.system_dir")
    );
    Ok(())
}

impl Registry {
    fn reservation(&self, desired: &Self) -> Self {
        let mut reserved = self.clone();
        reserved.names.clone_from(&desired.names);
        reserved.last_uid = desired.last_uid;
        reserved.last_gid = desired.last_gid;
        // Consume an approval before groupadd can run, but never issue a
        // deletion marker until groupdel and the postcondition both succeed.
        reserved
            .removed_groups
            .retain(|name, id| desired.removed_groups.get(name) == Some(id));
        reserved
    }

    fn load(dir: &Path) -> Result<Self> {
        if !dir.try_exists()? {
            return Ok(Self::default());
        }
        check_root(dir)?;
        let file = dir.join(REGISTRY);
        if !file.try_exists()? {
            ensure!(
                fs::read_dir(dir)?.next().is_none(),
                crate::language::Msg("server.ssh.registry_absent")
            );
            return Ok(Self::default());
        }
        let meta = fs::symlink_metadata(&file)?;
        ensure!(
            meta.is_file() && meta.uid() == 0 && meta.mode() & 0o077 == 0 && meta.nlink() == 1,
            crate::language::Msg("server.ssh.registry_access")
        );
        serde_json::from_slice(&runtime::read_limited(&file, 2 * 1024 * 1024)?)
            .map_err(|error| crate::language::Msg("server.ssh.registry_broken").because(error))
    }
    fn save(&self, dir: &Path) -> Result<()> {
        check_root(
            dir.parent()
                .ok_or(crate::language::Msg("server.ssh.parent"))?,
        )?;
        if !dir.try_exists()? {
            fs::create_dir(dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o711))?;
        }
        check_root(dir)?;
        let raw = serde_json::to_vec(self)?;
        ensure!(
            raw.len() <= 2 * 1024 * 1024,
            crate::language::Msg("server.ssh.registry_limit")
        );
        write_atomic(&dir.join(REGISTRY), raw, 0o600)
    }
}

pub async fn executor(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let writing = matches!(op, "linux-account-apply" | "linux-account-delete");
    ensure!(
        writing || matches!(op, "linux-accounts" | "linux-account-plan"),
        crate::language::Msg("server.ssh.linux_op")
    );
    let _hold = if writing {
        Some(runtime::lock(root)?)
    } else {
        None
    };
    let dir = Path::new(HOMES);
    let managed = Registry::load(dir)?;
    let live = Live::read(&managed).await?;
    if op == "linux-accounts" {
        return Ok(live.list(&managed));
    }
    let request: plan::Request = serde_json::from_value(data.clone())
        .map_err(|error| crate::language::Msg("server.ssh.linux_fields").because(error))?;
    let change = live.plan(&managed, &request)?;
    crate::ssh_config::guard_linux(data)?;
    change.guard_reuse()?;
    change.check_nss(&request).await?;
    let review = change.review(&managed, &live, &request)?;
    if !writing {
        return Ok(review);
    }
    confirm(op, data, &review)?;
    // NSS queries can take seconds. Re-read all local state while the
    // broker's operation lock is held, before reserving IDs or touching files.
    let live = Live::read(&managed).await?;
    let fresh = live
        .plan(&managed, &request)?
        .review(&managed, &live, &request)?;
    confirm(op, data, &fresh)?;
    // Repeat after the final OS inventory, under deployment.lock.
    crate::ssh_config::guard_linux(data)?;
    change.guard_reuse()?;
    ensure!(Registry::load(dir)? == managed, DRIFT);
    // Reserve new names and IDs before modifying the OS. There is no
    // automatic reverse userdel or recursive clean-up on an uncertain result.
    let reservation = managed.reservation(&change.desired);
    ensure!(
        serde_json::to_vec(&change.desired)?.len() <= 2 * 1024 * 1024,
        crate::language::Msg("server.ssh.registry_limit")
    );
    reservation.save(dir)?;
    if change.binary == "/usr/sbin/useradd" {
        // Never inherit pre-populated .ssh files, custom shell scripts or
        // other host-specific defaults from an administrator's skeleton.
        let empty = dir.join(EMPTY_SKEL);
        if !empty.try_exists()? {
            fs::create_dir(&empty)?;
        }
        check_root(&empty)?;
        ensure!(
            fs::read_dir(empty)?.next().is_none(),
            crate::language::Msg("server.ssh.home_empty")
        );
    }
    let ran = output(program(change.binary).args(&change.args), 15, 32 * 1024).await;
    let actual = Live::read(&change.desired)
        .await
        .map_err(|error| crate::language::Msg("server.ssh.os_result").because(error))?;
    ran.map_err(|error| crate::language::Msg("server.ssh.os_interrupted").because(error))?;
    change.verify(&live, &actual, &request)?;
    change
        .desired
        .save(dir)
        .map_err(|error| crate::language::Msg("server.ssh.registry_write").because(error))?;
    Ok(
        json!({"ok":true,"applied":true,"object":review["object"],"summary":review["summary"],"labels":{"summary":review["labels"]["summary"]}}),
    )
}

pub(crate) fn confirm(op: &str, data: &Value, review: &Value) -> Result<()> {
    ensure!(
        op == field(review, "operation")
            && data["confirm"] == true
            && data["prepared"] == review["prepared"]
            && text(data, "plan")? == text(review, "plan")?,
        crate::language::Msg("server.ssh.linux_plan")
    );
    if op == "linux-account-delete" {
        ensure!(
            text(data, "confirm_name")? == text(review, "name")?,
            crate::language::Msg("server.ssh.repeat_name")
        );
    } else if !review["previous_gid"].is_null() {
        ensure!(
            data["confirm_name"] == review["name"] && review["name"].is_string(),
            crate::language::Msg("server.ssh.reuse_group")
        );
    }
    Ok(())
}

pub async fn call(node: &Node, op: &str, data: Value) -> Result<Value> {
    let _guard = node
        .checks
        .try_acquire()
        .map_err(|error| crate::language::Msg("server.ssh.await_check").because(error))?;
    let write = matches!(op, "linux-account-apply" | "linux-account-delete");
    let _hold = if write {
        Some(node.write_slot().await?)
    } else {
        None
    };
    let mut reply = node
        .broker
        .run(Task::LinuxAccounts {
            action: op.into(),
            data,
        })
        .await?;
    if write {
        let target = format!("linux:{}", text(&reply, "object")?);
        let original = text(&reply, "summary")?;
        let summary = Text::from_server(&reply["labels"]["summary"])
            .unwrap_or_else(|| Text::original(original));
        node.db
            .record_text("linux-accounts", Some((&target, "owner", "done")), summary)
            .await?;
    }
    if op == "linux-accounts" {
        reply["audit"] = json!(node.db.events(Some("linux-accounts".into()), 20).await?);
    }
    Ok(reply)
}
