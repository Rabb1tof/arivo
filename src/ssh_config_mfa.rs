//! PAM is additive. The standard password stack is retained byte for byte;
//! users outside the managed list skip only the new OTP check. The seed,
//! emergency codes and authentication responses never enter the panel.
use super::*;

const START: &str = "# Arivo SSH second factor v1";
const END: &str = "# End Arivo SSH second factor";

pub(super) fn setup() -> Value {
    json!({
        "package":"libpam-google-authenticator",
        "guide":"https://manpages.debian.org/bookworm/libpam-google-authenticator/google-authenticator.1.en.html",
        "command":"google-authenticator -t -d -r 3 -R 30 -w 3",
        "instructions":Msg("server.ssh_policy.instructions").english(),
        "labels":{"instructions":Msg("server.ssh_policy.instructions").presentation()}
    })
}

pub(super) struct Pam {
    pub data: Option<host::Document>,
    pub base: String,
    pub stamp: String,
    pub reason: Option<Msg>,
}

fn suffix(factors: &BTreeMap<String, Binding>) -> String {
    let names = factors
        .iter()
        .filter(|(_, binding)| binding.method == Factor::Totp)
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    if names.is_empty() {
        return String::new();
    }
    let mut result = format!("\n{START}\n");
    for name in names {
        // Only a successful mismatch skips the OTP. pam_succeed_if has no
        // credentials to install at pam_setcred and may return PAM_IGNORE.
        // That result falls through, just like a matching account, and can
        // never skip pam_google_authenticator. Other errors fail closed.
        result.push_str(&format!("auth [success=1 auth_err=ignore ignore=ignore default=die] pam_succeed_if.so quiet user != {name}\nauth required pam_google_authenticator.so\n"));
    }
    result.push_str(&format!("{END}\n"));
    result
}

fn rules(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.split_ascii_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

fn standard(ssh: &str, common: &str) -> Result<()> {
    let list = rules(ssh);
    ensure!(
        list.iter()
            .filter(|s| s.as_str() == "@include common-auth")
            .count()
            == 1
            && list.iter().all(|line| matches!(
                line.as_str(),
                "@include common-auth"
                    | "@include common-account"
                    | "@include common-session"
                    | "@include common-password"
            ) || matches!(
                line.split_whitespace().next(),
                Some("account" | "session" | "-session" | "password")
            )),
        crate::language::Msg("server.ssh.pam_custom")
    );
    let stack = rules(common);
    ensure!(
        matches!(
            stack.first().map(String::as_str),
            Some(
                "auth [success=1 default=ignore] pam_unix.so nullok"
                    | "auth [success=1 default=ignore] pam_unix.so"
            )
        ) && stack
            .get(1)
            .is_some_and(|s| s == "auth requisite pam_deny.so")
            && stack
                .get(2)
                .is_some_and(|s| s == "auth required pam_permit.so")
            && (stack.len() == 3 || stack.len() == 4 && stack[3] == "auth optional pam_cap.so"),
        crate::language::Msg("server.ssh.pam_common")
    );
    Ok(())
}

pub(super) fn current(overlay: &Overlay, global: &str) -> Result<Pam> {
    let managed = suffix(&overlay.factors);
    let using_pam = global
        .lines()
        .any(|s| super::directive(s, "usepam") == Some("yes"));
    if !using_pam {
        ensure!(
            managed.is_empty(),
            crate::language::Msg("server.ssh.pam_restore")
        );
        return Ok(Pam {
            data: None,
            base: String::new(),
            stamp: String::new(),
            reason: Some(Msg("server.ssh_policy.pam_off")),
        });
    }
    let file = host::read(&host::path(host::PAM))?;
    let base = file
        .text
        .strip_suffix(&managed)
        .ok_or(crate::language::Msg("server.ssh.pam_changed"))?
        .to_owned();
    ensure!(
        !base.contains(START) && !base.contains(END),
        crate::language::Msg("server.ssh.pam_block")
    );
    let common = host::read(&host::path("/etc/pam.d/common-auth"))?;
    standard(&base, &common.text)?;
    let mut checks = vec![digest(&file.text), digest(&common.text)];
    for name in ["common-account", "common-session", "common-password"] {
        let doc = host::read(&host::path(&format!("/etc/pam.d/{name}")))?;
        ensure!(
            rules(&doc.text).iter().all(|line| matches!(
                line.split_whitespace().next(),
                Some("account" | "session" | "-session" | "password")
            )),
            crate::language::Msg("server.ssh.pam_extra")
        );
        checks.push(digest(doc.text));
    }
    let architecture = match std::env::consts::ARCH {
        "aarch64" => "aarch64-linux-gnu",
        _ => "x86_64-linux-gnu",
    };
    let ready = ["pam_succeed_if.so", "pam_google_authenticator.so"]
        .iter()
        .all(|module| {
            let path = host::path(&format!("/usr/lib/{architecture}/security/{module}"));
            host::trusted(&path, false).is_ok()
        });
    ensure!(
        ready || managed.is_empty(),
        crate::language::Msg("server.ssh.pam_module")
    );
    let reason = (!ready).then_some(Msg("server.ssh_policy.pam_install"));
    Ok(Pam {
        data: Some(file),
        base,
        stamp: digest(serde_json::to_vec(&checks)?),
        reason,
    })
}

pub(super) fn candidate(pam: &Pam, overlay: &Overlay) -> Result<Option<host::Document>> {
    let added = suffix(&overlay.factors);
    if let Some(old) = &pam.data {
        let text = format!("{}{added}", pam.base);
        ensure!(
            text.len() <= 256 * 1024,
            crate::language::Msg("server.ssh.pam_size")
        );
        return Ok(Some(host::Document {
            text,
            mode: old.mode,
        }));
    }
    ensure!(
        added.is_empty(),
        crate::language::Msg("server.ssh.pam_code")
    );
    Ok(None)
}

// Run with the account's own permissions and a read-only home. stat
// returns only metadata. grep -q exposes only the success of the mode check.
async fn as_user(user: &Account, args: &[&str]) -> Result<String> {
    let uid = format!("--uid={}", user.uid);
    let mut flags = vec![
        "--quiet",
        "--collect",
        "--wait",
        "--pipe",
        "--no-ask-password",
        &uid,
        "--property=ProtectHome=read-only",
        "--property=ProtectSystem=strict",
        "--property=PrivateTmp=true",
        "--property=PrivateDevices=true",
        "--property=PrivateNetwork=true",
        "--property=NoNewPrivileges=true",
        "--property=RuntimeMaxSec=5s",
        "--",
    ];
    flags.extend_from_slice(args);
    // Starting the isolated unit can outlast the first read deadline.
    // Retry only this read-only probe and only on an actual timeout.
    // An explicit refusal, missing file or invalid mode remains final.
    match host::run(host::RUN, &flags, 7, 256).await {
        Err(error)
            if error
                .chain()
                .any(|cause| cause.is::<tokio::time::error::Elapsed>()) =>
        {
            host::run(host::RUN, &flags, 7, 256).await
        }
        result => result,
    }
}

pub(super) async fn prepared(user: &Account) -> Result<()> {
    ensure!(
        user.uid != 0
            && (user.home == Path::new("/home").join(&user.name)
                || user.home == crate::linux_accounts::home(&user.name)),
        crate::language::Msg("server.ssh.totp_home")
    );
    let status = host::run("/usr/bin/passwd", &["-S", "--", &user.name], 4, 1024).await?;
    ensure!(
        status
            .split_ascii_whitespace()
            .take(2)
            .eq([user.name.as_str(), "P"]),
        crate::language::Msg("server.ssh.totp_password")
    );
    let file = user.home.join(".google_authenticator");
    let name = file
        .to_str()
        .ok_or(crate::language::Msg("server.ssh.check_home"))?;
    let stat = as_user(
        user,
        &["/usr/bin/stat", "--format=%u:%a:%h:%s:%f", "--", name],
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.prepare_factor").because(error))?;
    let parts = stat.trim().split(':').collect::<Vec<_>>();
    let [uid, mode, links, size, kind] = parts.as_slice() else {
        bail!(crate::language::Msg("server.ssh.factor_file"))
    };
    ensure!(
        uid.parse::<u32>()? == user.uid
            && matches!(*mode, "400" | "600")
            && *links == "1"
            && (16..=16384).contains(&size.parse::<u32>()?)
            && u32::from_str_radix(kind, 16)? & libc::S_IFMT == libc::S_IFREG,
        crate::language::Msg("server.ssh.personal_file")
    );
    as_user(
        user,
        &[
            "/usr/bin/grep",
            "-q",
            "-F",
            "-x",
            "--",
            "\" TOTP_AUTH",
            name,
        ],
    )
    .await
    .map_err(|error| crate::language::Msg("server.ssh.totp_file").because(error))?;
    Ok(())
}

pub(super) fn change(
    snapshot: &Snapshot,
    target: &str,
    method: &str,
    verify_user: &str,
) -> Result<(Overlay, Vec<Text>)> {
    let user = snapshot.account(target)?;
    ensure!(
        user.uid != 0 && user.name != verify_user && user.allowed && user.key && user.verified,
        crate::language::Msg("server.ssh.independent")
    );
    ensure!(
        !snapshot
            .effective
            .settings
            .password_users
            .contains_key(target),
        crate::language::Msg("server.ssh.password_exception")
    );
    let mut overlay = snapshot.overlay.clone();
    let mut steps = Vec::new();
    if method == "off" {
        ensure!(
            user.mfa.is_some() && overlay.factors.remove(target).is_some(),
            crate::language::Msg("server.ssh.managed_factor")
        );
        steps.push(Text {
            key: "server.ssh_policy.factor_off",
            args: json!({"target":target}),
        });
        steps.push(
            if snapshot.effective.settings.password {
                Msg("server.ssh_policy.factor_password")
            } else {
                Msg("server.ssh_policy.factor_key")
            }
            .into(),
        );
    } else {
        ensure!(
            overlay.factors.len() < 32 && user.mfa.is_none(),
            crate::language::Msg("server.ssh.factor_limit")
        );
        let selected = match method {
            "totp" => {
                if let Some(reason) = snapshot.pam.reason {
                    bail!(reason);
                }
                ensure!(
                    user.totp_ready,
                    crate::language::Msg("server.ssh.totp_first")
                );
                steps.push(Text {
                    key: "server.ssh_policy.totp",
                    args: json!({"target":target}),
                });
                Factor::Totp
            }
            "security-key" => {
                ensure!(
                    user.security_key,
                    crate::language::Msg("server.ssh.fido_first")
                );
                ensure!(
                    snapshot.security_keys,
                    crate::language::Msg("server.ssh.hardware_disabled")
                );
                steps.push(Text {
                    key: "server.ssh_policy.fido",
                    args: json!({"target":target}),
                });
                Factor::SecurityKey
            }
            _ => bail!(crate::language::Msg("server.ssh.factor_method")),
        };
        overlay.factors.insert(
            target.into(),
            Binding {
                uid: user.uid,
                method: selected,
            },
        );
    }
    Ok((overlay, steps))
}
