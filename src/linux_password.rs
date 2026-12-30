//! Changes a local, non-privileged, Arivo-managed account through PAM.
//! Neither the review nor the operation receipt contains password material.
use super::*;
use std::process::Stdio;
use tokio::{
    io::AsyncWriteExt,
    time::{Duration, timeout},
};

const RETRY: &str = "Учётная запись или настройки изменились. Проверьте пользователя заново";
const UNCERTAIN: &str = "Смена пароля не подтверждена. Проверьте состояние пользователя до повтора";

fn validate(password: &str) -> Result<()> {
    ensure!(
        (15..=128).contains(&password.chars().count())
            && password.len() <= 256
            && !password.contains(':')
            && !password.chars().any(char::is_control)
            && !password.trim().is_empty(),
        "Нужны 15–128 символов без двоеточия и управляющих символов, до 256 байт"
    );
    Ok(())
}

fn review(
    live: &Live,
    reg: &Registry,
    user: &str,
    prepared: i64,
    at: i64,
    revision: (u64, i64, i64),
) -> Result<Value> {
    ensure!(live.unavailable.is_empty(), "{}", live.unavailable);
    ensure!((at - 300..=at).contains(&prepared), RETRY);
    let account = live.managed_user(reg, user)?;
    let changing = reg.password_set.contains(user);
    let plan = digest(serde_json::to_vec(&(
        "linux-password",
        &live.stamp,
        account,
        changing,
        prepared,
        revision,
    ))?);
    Ok(
        json!({"plan":plan,"prepared":prepared,"user":user,"uid":account.uid,
        "changing":changing,"login":account.shell == SHELL}),
    )
}

// A UI hint, never a proof of eligibility: terminal_account still
// verifies actual system ownership, UID, shell and login on every start.
pub(crate) fn terminal_hint(user: &str, uid: u32) -> Option<Value> {
    let reg = Registry::load(Path::new(HOMES)).ok()?;
    Some(terminal_state(&reg, user, uid))
}

fn terminal_state(reg: &Registry, user: &str, uid: u32) -> Value {
    let managed = reg
        .users
        .get(user)
        .is_some_and(|u| u.uid == uid && u.shell == SHELL);
    json!({"managed":managed,"password":managed && reg.password_set.contains(user)})
}

pub(crate) async fn terminal_account(user: &str, uid: u32) -> Result<()> {
    ensure!(
        directory::allowed(user) && (20000..60000).contains(&uid),
        "Веб-терминал доступен для обычной учётной записи, созданной в Arivo"
    );
    let reg = Registry::load(Path::new(HOMES))?;
    let live = Live::read(&reg).await?;
    ensure!(live.unavailable.is_empty(), "{}", live.unavailable);
    let account = live.managed_user(&reg, user)?;
    ensure!(
        account.uid == uid && account.shell == SHELL,
        "Учётная запись изменилась или командная оболочка закрыта. Проверьте пользователя Linux"
    );
    ensure!(
        reg.password_set.contains(user),
        "Для входа в веб-терминал нужен пароль Linux. Если вы пользуетесь ключом, сохраните настройки и подключитесь своим SSH-клиентом."
    );
    Ok(())
}

fn revision() -> Result<(u64, i64, i64)> {
    // Detect a concurrent local password change without reading /etc/shadow.
    let m =
        fs::symlink_metadata("/etc/shadow").context("Проверьте локальную базу паролей Linux")?;
    ensure!(
        m.is_file() && m.uid() == 0 && m.mode() & 0o027 == 0,
        "Проверьте права базы паролей Linux"
    );
    Ok((m.ino(), m.ctime(), m.ctime_nsec()))
}

async fn set(user: &str, password: &str) -> Result<()> {
    validate(password)?;
    ensure!(
        directory::allowed(user),
        crate::problem::LINUX_NAME.describe(BLOCKED)
    );
    let mut child = program("/usr/sbin/chpasswd")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Не удалось запустить системную смену пароля Linux")?;
    let mut input = child.stdin.take().context(UNCERTAIN)?;
    let result = timeout(Duration::from_secs(15), async {
        input.write_all(user.as_bytes()).await?;
        input.write_all(b":").await?;
        input.write_all(password.as_bytes()).await?;
        input.write_all(b"\n").await?;
        drop(input);
        child.wait().await
    })
    .await
    .context(UNCERTAIN)?
    .context(UNCERTAIN)?;
    ensure!(
        result.success(),
        "Linux отклонил смену пароля. Проверьте правила паролей на этом сервере и обновите список"
    );
    Ok(())
}

pub(crate) async fn execute(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let writing = op == "ssh-password-apply";
    ensure!(
        writing || op == "ssh-password-plan",
        "Неизвестная операция с паролем"
    );
    ensure!(
        writing || data.get("password").is_none(),
        "Пароль вводится только после проверки"
    );
    let _hold = writing.then(|| runtime::lock(root)).transpose()?;
    let dir = Path::new(HOMES);
    let mut reg = Registry::load(dir)?;
    let user = text(data, "user")?;
    let prepared = if writing {
        data["prepared"].as_i64().context(RETRY)?
    } else {
        now()
    };
    let before = revision()?;
    let live = Live::read(&reg).await?;
    let plan = review(&live, &reg, user, prepared, now(), before)?;
    if !writing {
        return Ok(plan);
    }
    ensure!(
        data["confirm"] == true
            && data["confirm_user"] == user
            && data["plan"] == plan["plan"]
            && before == revision()?,
        RETRY
    );
    let password = data["password"].as_str().context("Введите пароль Linux")?;
    set(user, password).await?;
    ensure!(revision()? != before, UNCERTAIN);
    reg.password_set.insert(user.into());
    let after = Live::read(&reg).await.context(UNCERTAIN)?;
    ensure!(
        after.unavailable.is_empty() && after.managed_user(&reg, user).is_ok(),
        UNCERTAIN
    );
    reg.save(dir).context(
        "Пароль изменён, но подтвердить запись в реестре Arivo не удалось. Проверьте сервер",
    )?;
    Ok(json!({"applied":true,"user":user}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_protocol_boundaries_and_empty_values() {
        for value in [
            "",
            "               ",
            "demo",
            "first-line-long\nsecond:secret",
            "a test with : in it",
            "long enough password\r",
            "embedded\0control character",
        ] {
            assert!(validate(value).is_err());
        }
        assert!(validate("фраза для проверки длины").is_ok());
        assert!(validate(&"a".repeat(129)).is_err());
    }
    #[test]
    fn managed_password_change_is_bound_to_login_state_and_shadow_revision() -> Result<()> {
        let (mut live, mut reg) = directory::tests::setup()?;
        let uid = reg.users["lena"].uid;
        assert_eq!(terminal_state(&reg, "lena", uid)["password"], false);
        let initial = review(&live, &reg, "lena", 10, 10, (2, 3, 4))?;
        assert_eq!(initial["changing"], false);
        assert!(review(&live, &reg, "lena", 10, 311, (2, 3, 4)).is_err());
        assert!(review(&live, &reg, "root", 10, 11, (2, 3, 4)).is_err());
        assert!(review(&live, &reg, "existing", 10, 11, (2, 3, 4)).is_err());
        let newer = review(&live, &reg, "lena", 10, 12, (2, 3, 5))?;
        assert_ne!(initial["plan"], newer["plan"]);
        live.passwords.insert("lena".into(), "P".into());
        assert!(review(&live, &reg, "lena", 10, 12, (2, 3, 5)).is_err());
        reg.password_set.insert("lena".into());
        assert_eq!(terminal_state(&reg, "lena", uid)["password"], true);
        assert_eq!(terminal_state(&reg, "lena", uid + 1)["managed"], false);
        assert_eq!(
            review(&live, &reg, "lena", 10, 12, (2, 3, 5))?["changing"],
            true
        );
        assert!(live.user(&reg, "lena").is_ok());
        live.protected.insert("lena".into());
        assert!(review(&live, &reg, "lena", 10, 12, (2, 3, 5)).is_err());
        Ok(())
    }
}
