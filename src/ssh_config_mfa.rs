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
        "instructions":"Войдите по SSH под нужным обычным пользователем. Убедитесь, что у него есть пароль Linux. Если ~/.google_authenticator ещё нет, выполните команду без sudo. Сканируйте QR-код только в своём защищённом терминале, сохраните аварийные коды отдельно и завершите настройку. Не заменяйте существующий файл. Секреты и коды в Arivo не вводятся."
    })
}

pub(super) struct Pam {
    pub data: Option<host::Document>,
    pub base: String,
    pub stamp: String,
    pub reason: String,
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
        "В /etc/pam.d/sshd есть дополнительные факторы или нестандартные правила. Измените их вручную"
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
        "В common-auth действует нестандартная схема PAM. Arivo не меняет сторонние факторы"
    );
    Ok(())
}

pub(super) fn current(overlay: &Overlay, global: &str) -> Result<Pam> {
    let managed = suffix(&overlay.factors);
    let using_pam = global.lines().any(|s| s == "usepam yes");
    if !using_pam {
        ensure!(
            managed.is_empty(),
            "Восстановите PAM для действующего второго фактора"
        );
        return Ok(Pam {
            data: None,
            base: String::new(),
            stamp: String::new(),
            reason: "В OpenSSH выключен UsePAM. Можно использовать аппаратный ключ FIDO2.".into(),
        });
    }
    let file = host::read(&host::path(host::PAM))?;
    let base = file
        .text
        .strip_suffix(&managed)
        .context("Управляемые правила PAM изменены вручную. Перезапись отменена")?
        .to_owned();
    ensure!(
        !base.contains(START) && !base.contains(END),
        "Обнаружен неизвестный блок PAM"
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
            "Проверьте дополнительные правила PAM на сервере"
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
        "Модуль используемого второго фактора не найден. Восстановите пакет PAM"
    );
    let reason = if ready {
        String::new()
    } else {
        "Установите libpam-google-authenticator на этом сервере или выберите аппаратный ключ FIDO2."
            .into()
    };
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
        ensure!(text.len() <= 256 * 1024, "Файл PAM слишком велик");
        return Ok(Some(host::Document {
            text,
            mode: old.mode,
        }));
    }
    ensure!(added.is_empty(), "Для одноразового кода требуется PAM");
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
    host::run(host::RUN, &flags, 7, 256).await
}

pub(super) async fn prepared(user: &Account) -> Result<()> {
    ensure!(
        user.uid != 0
            && (user.home == Path::new("/home").join(&user.name)
                || user.home == crate::linux_accounts::home(&user.name)),
        "Для TOTP нужен обычный локальный домашний каталог"
    );
    let status = host::run("/usr/bin/passwd", &["-S", "--", &user.name], 4, 1024).await?;
    ensure!(
        status
            .split_ascii_whitespace()
            .take(2)
            .eq([user.name.as_str(), "P"]),
        "Сначала задайте пароль Linux выбранному пользователю"
    );
    let file = user.home.join(".google_authenticator");
    let name = file.to_str().context("Проверьте домашний каталог")?;
    let stat = as_user(
        user,
        &["/usr/bin/stat", "--format=%u:%a:%h:%s:%f", "--", name],
    )
    .await
    .context("Подготовьте второй фактор в SSH-терминале пользователя")?;
    let parts = stat.trim().split(':').collect::<Vec<_>>();
    let [uid, mode, links, size, kind] = parts.as_slice() else {
        bail!("Не удалось проверить файл второго фактора")
    };
    ensure!(
        uid.parse::<u32>()? == user.uid
            && matches!(*mode, "400" | "600")
            && *links == "1"
            && (16..=16384).contains(&size.parse::<u32>()?)
            && u32::from_str_radix(kind, 16)? & libc::S_IFMT == libc::S_IFREG,
        "Нужен обычный личный файл ~/.google_authenticator с правами 0400 или 0600 без ссылок"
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
    .context("Нужен настроенный файл TOTP, а не счётчик HOTP")?;
    Ok(())
}

pub(super) fn change(
    snapshot: &Snapshot,
    target: &str,
    method: &str,
    verify_user: &str,
) -> Result<(Overlay, Vec<String>)> {
    let user = snapshot.account(target)?;
    ensure!(
        user.uid != 0 && user.name != verify_user && user.allowed && user.key && user.verified,
        "Нужны отдельная обычная учётная запись с проверенным входом и другой резервный администратор"
    );
    ensure!(
        !snapshot
            .effective
            .settings
            .password_users
            .contains_key(target),
        "Сначала снимите индивидуальное исключение входа по паролю для выбранного пользователя"
    );
    let mut overlay = snapshot.overlay.clone();
    let mut steps = Vec::new();
    if method == "off" {
        ensure!(
            user.mfa.is_some() && overlay.factors.remove(target).is_some(),
            "Можно отключить только второй фактор, подключённый через Arivo"
        );
        steps.push(format!(
            "Снять дополнительную проверку Arivo для {target}. Файл TOTP и SSH-ключи сохранятся"
        ));
        steps.push(
            if snapshot.effective.settings.password {
                "Вход по паролю Linux снова разрешён общим правилом"
            } else {
                "Общее правило оставляет вход по ключу"
            }
            .into(),
        );
    } else {
        ensure!(
            overlay.factors.len() < 32 && user.mfa.is_none(),
            "Фактор уже действует или достигнут лимит в 32 пользователя"
        );
        let selected = match method {
            "totp" => {
                ensure!(snapshot.pam.reason.is_empty(), "{}", snapshot.pam.reason);
                ensure!(
                    user.totp_ready,
                    "Сначала подготовьте TOTP в терминале выбранного пользователя"
                );
                steps.push(format!("Для {target} нужны SSH-ключ, действующий пароль Linux и одноразовый код приложения"));
                Factor::Totp
            }
            "security-key" => {
                ensure!(
                    user.security_key,
                    "Сначала войдите с уже зарегистрированным аппаратным ключом FIDO2"
                );
                ensure!(
                    snapshot.security_keys,
                    "Текущая конфигурация SSH не позволяет проверить аппаратные ключи"
                );
                steps.push(format!("Для {target} разрешить только аппаратный FIDO2-ключ с обязательной проверкой PIN или биометрии"));
                Factor::SecurityKey
            }
            _ => bail!("Выберите способ подтверждения SSH"),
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
