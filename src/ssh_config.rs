//! Root-side, tentative OpenSSH policy changes. Configuration and PAM
//! recovery remain independent of the panel and of all SSH connections.
use crate::{
    language::{Msg, Text},
    runtime,
    ssh_protection::port_sync,
    util::{digest, text, write_atomic},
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

#[path = "ssh_config_policy.rs"]
mod policy;
use policy::{Account, Binding, Effective, Factor, Overlay};
pub(crate) use policy::{guard_group_reuse, guard_linux, rollback_compatible};
#[path = "ssh_config_host.rs"]
mod host;
pub(crate) use host::{openssh_version, trusted};
#[path = "ssh_config_mfa.rs"]
mod mfa;
#[path = "ssh_config_port.rs"]
mod port;
#[path = "ssh_config_recovery.rs"]
mod recovery;
pub(crate) use recovery::{arm_protection, disarm_protection, finish_protection};
#[cfg(test)]
#[path = "ssh_config/tests.rs"]
mod tests;
#[cfg(test)]
tokio::task_local! { static TEST_HOST:std::sync::Arc<tests::Fake>; }

#[cfg(test)]
pub(crate) fn test_listener() -> u16 {
    TEST_HOST.with(|h| h.port())
}

// Companion labels are for display only. Do not include them in the
// reviewed settings, session identity or rollback journal.
fn explain(row: &mut Value, key: &str, text: Option<&Text>) {
    row[key] = json!(text.map(Text::english).unwrap_or_default());
    if let Some(text) = text {
        row["labels"][key] = json!(text);
    }
}
fn explain_lines(row: &mut Value, key: &str, items: &[Text]) {
    row[key] = json!(items.iter().map(Text::english).collect::<Vec<_>>());
    row["labels"][key] = json!(items);
}

const PENDING: &str = "pending-ssh-config";
// OpenSSH 9.1 added the Z suffix to authorized_keys expiry-time.
pub(crate) const UTC_EXPIRY: (u32, u32) = (9, 1);
const PLAN_LIFE: i64 = 600;
const WINDOW: i64 = 180;
const DRIFT: crate::language::Msg = crate::language::Msg("server.ssh.config_drift");

// OpenSSH 10.5 prints mixed-case keywords in sshd -T, including -T -C.
// Only the keyword is case-insensitive. Paths, principals, key types and
// the original bytes used in review fingerprints must remain untouched.
pub(crate) fn directive<'a>(line: &'a str, expected: &str) -> Option<&'a str> {
    let (name, value) = line.split_once(' ')?;
    name.eq_ignore_ascii_case(expected).then_some(value)
}

pub(crate) fn guard(root: &Path) -> Result<()> {
    ensure!(
        fs::symlink_metadata(root.join(PENDING))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
        crate::language::Msg("server.ssh.pending")
    );
    Ok(())
}

// A standalone repair has no SSH ticket to approve. A coordinated rollback
// is also no longer an approvable trial, even if its timer has time left.
fn recovery_notice(root: &Path, pending: Option<&recovery::Trial>) -> Option<(&'static str, Msg)> {
    if let Some(trial) = pending {
        return trial.recovery_reason().map(|reason| ("combined", reason));
    }
    // recovery::pending has validated the marker before returning None.
    root.join(PENDING)
        .join("jail-only")
        .try_exists()
        .unwrap_or(false)
        .then_some(("standalone", Msg("server.ssh_jail.sync_pending")))
}

pub(crate) fn protection_notice(root: &Path) -> Result<Option<(&'static str, Msg)>> {
    Ok(recovery_notice(root, recovery::pending(root)?.as_ref()))
}

pub async fn recover(root: &Path, ticket: Option<&str>, boot: bool) -> Result<()> {
    ensure!(
        cfg!(test) || crate::install::root(),
        crate::language::Msg("server.ssh.recover_admin")
    );
    let _hold = runtime::lock_raw(root)?;
    if port_sync::recover(root, ticket, boot).await? {
        finish_protection(root).await;
        return Ok(());
    }
    recovery::expire(root, ticket, boot).await?;
    if boot {
        // A crash before publishing a trial may leave only the temporary
        // ordering against fail2ban.service, with no files to restore.
        finish_protection(root).await;
    }
    Ok(())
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
            .ok_or_else(|| anyhow::Error::new(crate::language::Msg("server.ssh.shell_missing")))
    }

    fn session(&self, user: &Account) -> Result<&host::Session> {
        host::verified(user, &self.sessions, &self.history, 0, &BTreeSet::new())
            .map(|r| r.0)
            .ok_or_else(|| anyhow::Error::new(crate::language::Msg("server.ssh.keep_connection")))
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
            None
        } else if !can_draft {
            Some(Msg("server.ssh_policy.no_admin"))
        } else if !self.effective.settings.publickey {
            Some(Msg("server.ssh_policy.password_required"))
        } else if root_admin.is_some() {
            Some(Msg("server.ssh_policy.root_required"))
        } else {
            Some(Msg("server.ssh_policy.sudo_required"))
        };
        let mut diagnostics: Vec<Text> = vec![Msg("server.ssh_policy.checked").into()];
        if self.history.is_empty() {
            diagnostics.push(Msg("server.ssh_policy.no_history").into());
        }
        if let Some(reason) = &self.service.port_reason {
            diagnostics.push(reason.clone());
        }
        if !self.timed_keys {
            diagnostics.push(Msg("server.ssh_policy.timed_keys").into());
        } else if self.effective.settings.publickey && !self.effective.settings.managed_keys {
            diagnostics.push(Msg("server.ssh_policy.source").into());
            if !eligible && root_admin.is_some() {
                diagnostics.push(Msg("server.ssh_policy.root_only").into());
            }
        }
        let users = self
            .users
            .iter()
            .map(|user| {
                let mut item = json!(user);
                explain(&mut item, "login_reason", user.login_reason.as_ref());
                explain(&mut item, "mfa_reason", user.mfa_reason.as_ref());
                item
            })
            .collect::<Vec<_>>();
        let mut view = json!({"available":true,"editable":eligible,"can_draft":can_draft,"auth_controls":true,"timed_keys":self.timed_keys,"root_admin":root_admin.is_some(),"prepare_root":prepare_root,
            "settings":self.effective.settings,"users":users,"groups":self.groups,
            "socket":self.service.socket,"port_source":self.service.port_reason.is_none().then(||self.origin.label()),"port_editable":self.service.port_reason.is_none(),"port_sync_supported":true,
            "totp_available":self.pam.reason.is_none(),"mfa_setup":mfa::setup()});
        if let Some(source) = self
            .service
            .activation
            .as_ref()
            .and_then(port::Socket::source)
        {
            view["socket_source"] = json!(source);
        }
        explain(&mut view, "reason", reason.map(Msg::presentation).as_ref());
        explain(&mut view, "port_reason", self.service.port_reason.as_ref());
        explain(
            &mut view,
            "totp_reason",
            self.pam.reason.map(Msg::presentation).as_ref(),
        );
        explain_lines(&mut view, "diagnostics", &diagnostics);
        view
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
            .ok_or(crate::language::Msg("server.ssh.factor_changed"))?;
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
        crate::language::Msg("server.ssh.global")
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
            crate::language::Text {
                key: "server.checks.openssh",
                args: serde_json::json!({"user": u.name.to_string()})
            }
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
        service.port_reason = Some(Msg("server.ssh_policy.different_ports").into());
    }
    let origin =
        port::Source::inspect(&base, &includes, effective.settings.port).unwrap_or_else(|error| {
            if service.port_reason.is_none() {
                service.port_reason = Some(crate::problem::detail(&error));
            }
            port::Source::Managed
        });
    effective.settings.password_users = overlay.overrides();
    ensure!(
        !effective.settings.key_only
            || (overlay.factors.is_empty() && effective.settings.password_users.is_empty()),
        crate::language::Msg("server.ssh.conflict")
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
        .find_map(|s| directive(s, "pubkeyacceptedalgorithms"))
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
                    user.login_reason = Some(Msg("server.ssh_policy.keys_unverified").into());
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
                user.login_reason = Some(Msg("server.ssh_policy.keys_off").into());
            } else if user.login_reason.is_none() {
                user.login_reason = Some(host::login_reason(user, &sessions, &history).into());
            }
            user.mfa_reason = user.login_reason.clone();
        } else if user.uid != 0 && details && user.mfa.is_none() && pam.reason.is_none() {
            match mfa::prepared(user).await {
                Ok(()) => user.totp_ready = true,
                Err(error) => user.mfa_reason = Some(crate::problem::detail(&error)),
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
    protection: Option<port_sync::Change>,
    manual: bool,
    firewall: String,
}

struct Draft {
    next: host::Document,
    port: Option<PortUpdate>,
    pam: Option<host::Document>,
    desired: Effective,
    users: Vec<Account>,
    summary: Text,
    changes: Vec<Text>,
    warnings: Vec<Text>,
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
        .map_err(|error| crate::language::Msg("server.ssh.sudo_check").because(error))?;
    ensure!(
        privileges.lines().any(|s| matches!(
            s.split_ascii_whitespace().collect::<String>().as_str(),
            "(ALL:ALL)ALL" | "(ALL)ALL" | "(ALL:ALL)NOPASSWD:ALL" | "(ALL)NOPASSWD:ALL"
        )),
        crate::language::Msg("server.ssh.sudo_missing")
    );
    Ok(digest(privileges))
}

// Keep complete entries in the bounded status summary. The review below
// always exposes every change and warning, even for long access lists.
fn summary(changes: &[Text]) -> Text {
    fn join(rows: &[Text]) -> Text {
        if let [one] = rows {
            return one.clone();
        }
        let (first, next) = rows.split_at(rows.len() / 2);
        Text {
            key: "server.ssh_policy.sequence",
            args: json!({"first":join(first),"next":join(next)}),
        }
    }
    let mut shown = Vec::new();
    let mut length = 0;
    for (index, change) in changes.iter().enumerate() {
        length += change.english().chars().count() + 2;
        if length > 560 || (index == 7 && changes.len() > 8) {
            shown.push(Text {
                key: "server.ssh_policy.more",
                args: json!({"count":changes.len()-index}),
            });
            break;
        }
        shown.push(change.clone());
    }
    if shown.is_empty() {
        Text::literal("")
    } else {
        join(&shown)
    }
}

async fn draft(root: &Path, current: &Snapshot, mfa_op: bool, data: &Value) -> Result<Draft> {
    let verify_user = text(data, "verify_user")?;
    let backup = current.account(verify_user)?;
    let mut warnings: Vec<Text> = vec![
        Msg("server.ssh_policy.keep_open").into(),
        Msg("server.ssh_policy.deadline").into(),
    ];
    let via_root = backup.uid == 0;
    let bootstrap = via_root && data["changes"].get("managed_keys").is_some();
    if via_root {
        ensure!(!mfa_op, crate::language::Msg("server.ssh.sudo_factor"));
        ensure!(
            current.root_admin().is_some() && backup.key && backup.verified,
            crate::language::Msg("server.ssh.root_open")
        );
        if bootstrap {
            ensure!(
                data["changes"] == json!({"managed_keys":true}),
                crate::language::Msg("server.ssh.source_first")
            );
            warnings.push(Msg("server.ssh_policy.root_source").into());
        } else {
            warnings.push(Msg("server.ssh_policy.root_verify").into());
        }
    }
    let (mut candidate, desired, changes, user, method) = if mfa_op {
        ensure!(
            current.effective.settings.publickey && !current.effective.settings.key_only,
            crate::language::Msg("server.ssh.factor_keys")
        );
        let target = text(data, "user")?;
        let method = text(data, "method")?;
        let (overlay, steps) = mfa::change(current, target, method, verify_user)?;
        warnings.push(Text {
            key: "server.ssh_policy.two_sessions",
            args: json!({"target":target,"verify_user":verify_user}),
        });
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
        warnings.push(Msg("server.ssh_policy.password_independent").into());
    }
    let admin = if verify_password {
        ensure!(
            !mfa_op && !via_root && desired.settings.password_for(backup),
            crate::language::Msg("server.ssh.sudo_password")
        );
        warnings.push(Msg("server.ssh_policy.confirm_password").into());
        if !desired.settings.publickey && current.effective.settings.publickey {
            let affected = current
                .users
                .iter()
                .filter(|u| u.allowed && !desired.settings.password_for(u))
                .count();
            warnings.push(Text {
                key: "server.ssh_policy.affected",
                args: json!({"affected":affected}),
            });
        }
        host::password_session(
            backup,
            &current.sessions,
            &current.history,
            0,
            &BTreeSet::new(),
        )
        .ok_or(crate::language::Msg("server.ssh.verify_password"))?
    } else {
        if via_root {
            ensure!(
                desired.settings.allows(backup)
                    && matches!(desired.settings.root.as_str(), "yes" | "prohibit-password"),
                crate::language::Msg("server.ssh.root_blocked")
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
        crate::language::Msg("server.ssh.factor_blocked")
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
            crate::language::Msg("server.ssh.utc_expiry")
        );
        host::check_managed()?;
    }
    let port = if current.effective.settings.port != desired.settings.port {
        if let Some(reason) = &current.service.port_reason {
            bail!(reason.clone());
        }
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
        warnings.push(Text {
            key: "server.ssh_policy.port_source",
            args: json!({"source":current.origin.label(),"port":desired.settings.port.to_string()}),
        });
        warnings.push(if manual {
            Msg("server.ssh_policy.firewall").into()
        } else {
            Msg("server.ssh_policy.ufw").into()
        });
        if let Some(socket) = &current.service.activation {
            if let Some(edit) = socket.edit(desired.settings.port)? {
                warnings.push(Text {
                    key: "server.ssh_socket.override",
                    args: json!({"source":socket.source()}),
                });
                ensure!(
                    host::read(&port::socket_path(&edit.name)?)? == edit.before,
                    DRIFT
                );
            }
            warnings.push(Msg("server.ssh_policy.restart").into());
        }
        let protection = if data["sync_protection"] == true {
            warnings.push(Msg("server.ssh_socket.protection").into());
            Some(port_sync::prepare(current.effective.settings.port, desired.settings.port).await?)
        } else {
            warnings.push(Msg("server.ssh_policy.check_protection").into());
            None
        };
        Some(PortUpdate {
            edit,
            control: admin.stamp(),
            socket: current.service.activation.clone(),
            protection,
            manual,
            firewall,
        })
    } else {
        ensure!(
            data.get("sync_protection").is_none(),
            Msg("server.ssh_socket.invalid_sync")
        );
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
    let mut fingerprint = digest(serde_json::to_vec(&(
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
    if let Some(change) = port.as_ref().and_then(|p| p.protection.as_ref()) {
        fingerprint = digest(serde_json::to_vec(&(&fingerprint, change))?);
    }
    let summary = summary(&changes);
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
    let fields = data
        .as_object()
        .ok_or(crate::language::Msg("server.ssh.parameters"))?;
    let supported = match op {
        "ssh-config" => &[][..],
        "ssh-config-plan" => &["verify_user", "changes", "sync_protection"][..],
        "ssh-config-apply" => &[
            "verify_user",
            "changes",
            "plan",
            "confirm",
            "request_id",
            "verified_network",
            "sync_protection",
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
        _ => bail!(crate::language::Msg("server.ssh.unsupported")),
    };
    ensure!(
        fields.keys().all(|k| supported.contains(&k.as_str())),
        crate::language::Msg("server.ssh.no_secrets")
    );
    if let Some(sync) = fields.get("sync_protection") {
        ensure!(
            sync == true && data["changes"]["port"].is_u64(),
            Msg("server.ssh_socket.invalid_sync")
        );
    }
    if op.ends_with("-apply") || op.ends_with("-confirm") {
        ensure!(
            data["confirm"] == true,
            crate::language::Msg("server.ssh.confirm")
        );
    }
    Ok(())
}

async fn status(root: &Path, just_applied: Option<Snapshot>) -> Result<Value> {
    let pending = recovery::pending(root)?;
    let recovering = recovery_notice(root, pending.as_ref());
    let mut observed = Value::Null;
    // The apply path just verified this same configuration under the
    // deployment lock. Do not spend the trial window inspecting it twice.
    // Every subsequent status or confirmation still gets a fresh snapshot.
    let snapshot = match just_applied {
        Some(verified) if pending.is_some() => Ok(verified),
        _ => {
            inspect_with(
                root,
                pending.is_none() && recovering.is_none(),
                Some(&mut observed),
            )
            .await
        }
    };
    let mut view = match &snapshot {
        Ok(state) => state.public(),
        Err(error) => {
            let failure = crate::problem::detail(error);
            let mut view = json!({"available":host::path("/usr/sbin/sshd").is_file(),"editable":false,
            "users":[],"groups":[],"settings":Value::Null,"observed":observed,
            "socket":false,"port_editable":false,"totp_available":false,"mfa_setup":mfa::setup()});
            explain(&mut view, "reason", Some(&failure));
            explain_lines(&mut view, "diagnostics", &[failure]);
            explain(
                &mut view,
                "port_reason",
                Some(&Msg("server.ssh_policy.service").presentation()),
            );
            explain(
                &mut view,
                "totp_reason",
                Some(&Msg("server.ssh_policy.login_first").presentation()),
            );
            view
        }
    };
    view["pending"] = if let Some((kind, reason)) = recovering {
        view["protection_recovery"] = json!(true);
        view["protection_recovery_kind"] = json!(kind);
        for key in [
            "editable",
            "can_draft",
            "port_editable",
            "prepare_root",
            "totp_available",
        ] {
            view[key] = json!(false);
        }
        for key in ["reason", "port_reason", "totp_reason"] {
            explain(&mut view, key, Some(&reason.presentation()));
        }
        Value::Null
    } else if let Some(active) = pending {
        view["editable"] = json!(false);
        active.public(root, snapshot.as_ref().ok())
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
        return status(root, None).await;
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
        return status(root, None).await;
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
            crate::language::Msg("server.ssh.confirm_port")
        );
    } else {
        ensure!(
            data.get("verified_network").is_none(),
            crate::language::Msg("server.ssh.select_port")
        );
    }
    let verified = recovery::apply(root, current, proposal, text(data, "plan")?).await?;
    status(root, Some(verified)).await
}
