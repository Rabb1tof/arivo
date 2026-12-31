use crate::{
    now,
    store::{Store, get, put},
    trace::Trace,
    util::{digest, field, ident, random_token, secure_eq, text},
};
use anyhow::{Context, Result, bail, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use base64::{Engine, engine::general_purpose::STANDARD};
use data_encoding::BASE32_NOPAD;
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, io::Read, process::Stdio, sync::Arc};
use tokio::{
    io::AsyncWriteExt,
    sync::{Mutex, Semaphore, watch},
};
use totp_rs::{Algorithm, TOTP};
use webauthn_rs::prelude::*;

#[path = "account.rs"]
mod account;
#[path = "members.rs"]
pub mod members;

const SESSION_SECS: i64 = 12 * 3600;
const INVALID: &str = "Проверьте данные для входа";
#[derive(Serialize, Deserialize)]
struct Owner {
    name: String,
    id: Uuid,
    password: Option<String>,
    totp: Option<String>,
    last_step: u64,
    keys: Vec<SavedKey>,
    #[serde(default)]
    epoch: u64,
}
#[derive(Serialize, Deserialize)]
struct SavedKey {
    #[serde(default)]
    name: String,
    #[serde(default)]
    created: i64,
    origin: String,
    key: Passkey,
}
#[derive(Serialize, Deserialize)]
struct Activation {
    hash: String,
    expires: i64,
    recover: bool,
}
struct Enroll {
    expires: i64,
    ticket: String,
    name: String,
    id: Uuid,
    secret: String,
    registration: Option<PasskeyRegistration>,
    origin: String,
    recover: bool,
}
struct Challenge {
    expires: i64,
    origin: String,
    auth: PasskeyAuthentication,
}
struct Session {
    member: Option<Uuid>,
    change: Option<account::Change>,
    proof: Option<account::Proof>,
    pair_until: i64,
    expires: i64,
    origin: String,
    owner: String,
    cookie_hash: Option<String>,
    revoked: watch::Sender<bool>,
}
#[derive(Clone)]
pub struct Grant {
    pub member: Option<Uuid>,
    pub origin: String,
    pub owner: String,
    pub expires: i64,
    pub revoked: watch::Receiver<bool>,
    pub key: String,
}
impl Grant {
    pub async fn ended(&self) {
        let mut rx = self.revoked.clone();
        if *rx.borrow() {
            return;
        }
        tokio::select! {
            _=tokio::time::sleep(std::time::Duration::from_secs((self.expires-now()).max(0) as u64))=>{},
            _=rx.changed()=>{}
        }
    }
}
#[derive(Default)]
struct State {
    sessions: HashMap<String, Session>,
    enrollment: Option<Enroll>,
    challenges: HashMap<String, Challenge>,
    change_failures: std::collections::VecDeque<i64>,
    attempts: std::collections::VecDeque<i64>,
    handoff: Option<(String, String, i64)>,
}
impl State {
    fn prune(&mut self, ts: i64) {
        self.sessions.retain(|_, s| s.expires > ts);
        self.challenges.retain(|_, s| s.expires > ts);
        self.change_failures.retain(|&t| t > ts - 60);
        if self.enrollment.as_ref().is_some_and(|s| s.expires <= ts) {
            self.enrollment = None;
        }
        self.attempts.retain(|&t| t > ts - 60);
    }
    fn revoke(&mut self) {
        for s in self.sessions.values() {
            s.revoked.send_replace(true);
        }
        self.sessions.clear();
        self.challenges.clear();
        self.change_failures.clear();
        self.handoff = None;
    }
}
#[derive(Clone)]
pub struct Auth {
    db: Store,
    inner: Arc<Mutex<State>>,
    gate: Arc<Semaphore>,
}

pub(super) fn member_language_key(id: Uuid) -> String {
    format!("display-language:member:{id}")
}

// Preferences live outside the owner and member documents. Updating them
// cannot change invitations, roles, credential epochs or pending reviews.
fn language_key(db: &rusqlite::Connection, member: Option<Uuid>) -> Result<String> {
    if let Some(id) = member {
        return Ok(member_language_key(id));
    }
    let owner = get::<Owner>(db, "owner")?.context(INVALID)?;
    Ok(format!("display-language:owner:{}", owner.id))
}

impl Auth {
    pub(crate) async fn display_language(&self, member: Option<Uuid>) -> &'static str {
        // A missing, corrupt or temporarily unsupported preference must
        // never block sign-in. Keep the saved value intact on downgrade.
        let saved = self
            .db
            .run(move |db| {
                let key = language_key(db, member)?;
                get::<String>(db, &key)
            })
            .await
            .ok()
            .flatten();
        crate::language::resolve("panel", saved.as_deref().unwrap_or_default()).tag()
    }

    pub(crate) async fn save_language(&self, grant: &Grant, data: &Value) -> Result<Value> {
        ensure!(
            data.as_object().is_some_and(|o| o.len() == 1),
            "Choose only your own display language"
        );
        let tag = crate::language::choice("panel", field(data, "language"))
            .with_context(|| crate::language::current().format("language.invalid", &json!({})))?;
        // Directory updates and session revocation acquire this same lock
        // through commit. Recheck the live grant before writing its own key.
        let state = self.inner.lock().await;
        let session = state.sessions.get(&grant.key).context(INVALID)?;
        ensure!(
            !*grant.revoked.borrow()
                && session.member == grant.member
                && session.origin == grant.origin
                && session.expires > now(),
            INVALID
        );
        let member = session.member;
        self.db
            .run(move |db| {
                let key = language_key(db, member)?;
                put(db, &key, &tag)
            })
            .await
            .with_context(|| {
                crate::language::current().format("language.save_failed", &json!({}))
            })?;
        Ok(json!({"language":tag}))
    }
}

fn web(origin: &str) -> Result<Webauthn> {
    let url = Url::parse(origin)?;
    let rp = url
        .domain()
        .context("Ключи доступа доступны на домене или localhost")?;
    ensure!(
        url.scheme() == "https" || rp == "localhost",
        "Для ключа доступа необходим HTTPS"
    );
    Ok(WebauthnBuilder::new(rp, &url)?.rp_name("Arivo").build()?)
}
fn totp(secret: &str, name: &str) -> Result<TOTP> {
    Ok(TOTP::new(
        Algorithm::SHA1,
        6,
        0,
        30,
        BASE32_NOPAD.decode(secret.as_bytes())?,
        Some("Arivo".to_string()),
        name.into(),
    )?)
}
fn otp_step(secret: &str, name: &str, token: &str, time: u64, last: u64) -> Result<u64> {
    let t = totp(secret, name)?;
    let step = time / 30;
    Trace::reason("Код 2FA неверен или истёк");
    for x in [step, step.saturating_sub(1), step + 1] {
        if t.check(token, x * 30) {
            if x > last {
                return Ok(x);
            }
            Trace::reason("Код 2FA уже использован. Дождитесь следующего кода");
        }
    }
    bail!(INVALID)
}

#[derive(Serialize, Deserialize)]
struct PasswordRequest {
    password: String,
    encoded: Option<String>,
}
fn argon(req: PasswordRequest) -> Result<String> {
    ensure!(
        (12..=256).contains(&req.password.len()),
        "Пароль должен содержать от 12 до 256 байт"
    );
    let argon = Argon2::default();
    match req.encoded {
        None => Ok(argon
            .hash_password(req.password.as_bytes(), &SaltString::generate(&mut OsRng))?
            .to_string()),
        Some(hash) => {
            let v = PasswordHash::new(&hash)?;
            ensure!(
                v.algorithm.as_str() == "argon2id",
                "Invalid password format"
            );
            ensure!(
                argon.verify_password(req.password.as_bytes(), &v).is_ok(),
                INVALID
            );
            Ok("ok".into())
        }
    }
}
/// Executed under the unprivileged service UID. Keeping the password check
/// short-lived releases Argon2's working memory even with a caching allocator.
pub fn password_worker() -> Result<()> {
    let req: PasswordRequest = serde_json::from_reader(std::io::stdin().lock().take(4096))?;
    std::io::Write::write_all(&mut std::io::stdout().lock(), argon(req)?.as_bytes())?;
    Ok(())
}
async fn password(value: &str, encoded: Option<String>) -> Result<String> {
    let req = PasswordRequest {
        password: value.to_owned(),
        encoded,
    };
    if cfg!(test) {
        return tokio::task::spawn_blocking(move || argon(req)).await?;
    }
    let mut child = tokio::process::Command::new(std::env::current_exe()?)
        .arg("password-worker")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut stdin = child.stdin.take().context("No password pipe")?;
    stdin.write_all(&serde_json::to_vec(&req)?).await?;
    drop(stdin);
    let r = tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
        .await??;
    ensure!(r.status.success(), INVALID);
    Ok(String::from_utf8(r.stdout)?)
}

/// Invoked locally by the owner from a TTY, never returned by the web API.
pub async fn issue(db: &Store, recover: bool) -> Result<String> {
    let code = random_token(24);
    let a = Activation {
        hash: digest(&code),
        expires: now() + 600,
        recover,
    };
    db.run(move |c| {
        let t = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let exists = get::<Owner>(&t, "owner")?.is_some();
        ensure!(
            recover == exists,
            "Владелец уже зарегистрирован или восстановление не требуется"
        );
        put(&t, "activation", &a)?;
        t.commit()?;
        Ok(())
    })
    .await?;
    Ok(code)
}

impl Auth {
    pub fn new(db: Store) -> Self {
        Self {
            db,
            inner: Default::default(),
            gate: Arc::new(Semaphore::new(1)),
        }
    }

    // A cookie is shared across ports. Require the independent per-tab value
    // in the Authorization header too. Non-browser API clients retain their
    // existing bearer contract and never receive browser session cookies.
    pub async fn bind_browser(&self, token: &str) -> Result<String> {
        let value = random_token(32);
        let mut state = self.inner.lock().await;
        let key = digest(token);
        let session = state.sessions.get_mut(&key).context(INVALID)?;
        session.cookie_hash = Some(digest(&value));
        Ok(value)
    }

    pub fn cookie_name(token: &str) -> String {
        format!("arivo_{}", &digest(token)[..24])
    }

    pub async fn check(&self, token: &str, origin: &str, cookies: &str) -> Option<Grant> {
        if token.len() != 43 {
            return None;
        }
        let key = digest(token);
        let mut state = self.inner.lock().await;
        state.prune(now());
        let s = state.sessions.get(&key)?;
        if s.origin != origin {
            return None;
        }
        if let Some(expected) = &s.cookie_hash {
            let name = Self::cookie_name(token);
            let value = cookies
                .split(';')
                .filter_map(|s| s.trim().split_once('='))
                .find_map(|(k, v)| (k == name).then_some(v))?;
            if value.len() != 43 || !secure_eq(expected, &digest(value)) {
                return None;
            }
        }
        Some(Grant {
            member: s.member,
            origin: origin.into(),
            owner: s.owner.clone(),
            expires: s.expires,
            revoked: s.revoked.subscribe(),
            key,
        })
    }
    pub async fn logout(&self, grant: &Grant, all: bool) {
        let mut state = self.inner.lock().await;
        if all && let Some(id) = grant.member {
            state.revoke_member(id)
        } else if all {
            state.revoke()
        } else if let Some(s) = state.sessions.remove(&grant.key) {
            s.revoked.send_replace(true);
        }
    }

    pub async fn create_handoff(&self, grant: &Grant, origin: &str) -> Result<String> {
        ensure!(grant.member.is_none(), INVALID);
        let mut state = self.inner.lock().await;
        ensure!(state.sessions.contains_key(&grant.key), INVALID);
        let token = random_token(24);
        state.handoff = Some((origin.to_owned(), digest(&token), now() + 600));
        Ok(token)
    }
    pub async fn restrict_sessions(&self, keep: impl Fn(&str) -> bool) {
        let mut s = self.inner.lock().await;
        s.sessions.retain(|_, v| {
            let active = keep(&v.origin);
            if !active {
                v.revoked.send_replace(true);
            }
            active
        });
        s.challenges.retain(|_, c| keep(&c.origin));
        s.handoff = None;
    }
    pub async fn status(&self, origin: &str) -> Result<Value> {
        let owner = self.db.load::<Owner>("owner").await?;
        let active = self
            .db
            .load::<Activation>("activation")
            .await?
            .is_some_and(|a| a.expires > now());
        let pending = self
            .inner
            .lock()
            .await
            .handoff
            .as_ref()
            .is_some_and(|(o, _, ts)| o == origin && *ts > now());
        Ok(
            json!({"handoff":pending,"registered":owner.is_some(),"activation":active,
            "passkey":web(origin).is_ok(),"has_key":owner.as_ref().is_some_and(|o|o.keys.iter().any(|k|k.origin==origin)),
            "password":owner.as_ref().is_some_and(|o|o.password.is_some()),
            "totp":owner.as_ref().is_some_and(|o|o.totp.is_some())}),
        )
    }

    pub async fn handle(
        &self,
        action: &str,
        origin: &str,
        data: &Value,
        grant: Option<Grant>,
    ) -> Result<Value> {
        if !action.starts_with("account") {
            Trace::user(field(data, "name"));
            Trace::method(match action {
                "login" if data.get("otp").is_some() => "Пароль и 2FA",
                "login" => "Пароль",
                "key-start" | "key-login" => "Passkey",
                "handoff" => "Код перехода",
                "begin" | "activate" => "Активация",
                _ => "Вход",
            });
        }
        let _slot = self
            .gate
            .try_acquire()
            .context("Попробуйте ещё раз через несколько секунд")?;
        if action.starts_with("account") {
            let g = grant.context(INVALID)?;
            ensure!(g.member.is_none(), INVALID);
            return self.account(action, origin, data, &g).await;
        }
        {
            let mut s = self.inner.lock().await;
            s.prune(now());
            if s.attempts.len() >= 16 {
                drop(s);
                Trace::reason("Превышено число попыток за минуту");
                let _ = self
                    .db
                    .record(
                        "security",
                        Some(("login", "attempt", "failed")),
                        "Неудачная попытка входа",
                    )
                    .await;
                bail!("Слишком много попыток. Повторите через минуту")
            }
            s.attempts.push_back(now());
        }
        let r = self.login(action, origin, data).await;
        if r.is_err() {
            let _ = self
                .db
                .record(
                    "security",
                    Some(("login", "attempt", "failed")),
                    "Неудачная попытка входа",
                )
                .await;
        }
        r
    }

    async fn login(&self, action: &str, origin: &str, data: &Value) -> Result<Value> {
        let mut owner = self.db.load::<Owner>("owner").await?;
        if matches!(action, "join" | "member-login")
            || (action == "login"
                && owner
                    .as_ref()
                    .is_some_and(|o| o.name != field(data, "name")))
        {
            let (id, name) = self.member_login(action, data).await?;
            return self.create_session(origin, &name, Some(id), false).await;
        }
        Trace::reason(match action {
            "begin" => "Код активации неверен, уже использован или истёк",
            "activate" => "Запрос настройки истёк или принадлежит другому адресу",
            "handoff" => "Код перехода неверен, истёк или выдан для другого адреса",
            "key-start" | "key-login" => "Ключ доступа не подтверждён для этого адреса",
            _ => "Указанный логин не совпадает с логином владельца",
        });
        match action {
            "handoff" => {
                let mut s = self.inner.lock().await;
                let (url, hash, expires) = s.handoff.as_ref().context(INVALID)?;
                ensure!(
                    url == origin
                        && *expires > now()
                        && secure_eq(hash, &digest(text(data, "code")?.trim())),
                    INVALID
                );
                s.handoff = None;
            }
            "begin" => {
                let name = ident(text(data, "name")?)?.to_string();
                let hash = digest(text(data, "code")?.trim());
                let recover = self
                    .db
                    .run(move |c| {
                        let tx =
                            c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                        let hint=if get::<Owner>(&tx,"owner")?.is_some(){
                            "Код восстановления неверен или истёк. Получите новый через SSH командой sudo arivo setup-code --recover."
                        }else{
                            "Код неверен, заменён или истёк. Выполните на сервере sudo arivo setup-code и введите последний код."
                        };
                        let a = get::<Activation>(&tx, "activation")?.context(hint)?;
                        ensure!(a.expires > now() && secure_eq(&a.hash, &hash), hint);
                        tx.execute("DELETE FROM kv WHERE k='activation'", [])?;
                        tx.commit()?;
                        Ok(a.recover)
                    })
                    .await?;
                let id = owner.as_ref().map_or_else(Uuid::new_v4, |o| o.id);
                let (secret, qr) = account::factor(&name)?;
                let ticket = random_token(32);
                let registration = web(origin)
                    .ok()
                    .and_then(|w| w.start_passkey_registration(id, &name, &name, None).ok());
                let (options, registration) = match registration {
                    Some((ccr, s)) => (Some(ccr), Some(s)),
                    None => (None, None),
                };
                let result = json!({"ticket":ticket,"secret":secret,"qr":qr,"options":options});
                self.inner.lock().await.enrollment = Some(Enroll {
                    ticket: digest(&ticket),
                    expires: now() + 600,
                    id,
                    name,
                    secret,
                    registration,
                    origin: origin.into(),
                    recover,
                });
                return Ok(result);
            }
            "activate" => {
                let hash = digest(text(data, "ticket")?);
                let mut s = self.inner.lock().await;
                let e = s
                    .enrollment
                    .as_ref()
                    .context("Запросите новый код через SSH")?;
                ensure!(
                    e.expires > now() && secure_eq(&e.ticket, &hash) && e.origin == origin,
                    INVALID
                );
                let mut new = Owner {
                    name: e.name.clone(),
                    id: e.id,
                    keys: vec![],
                    totp: None,
                    password: None,
                    last_step: 0,
                    epoch: owner.as_ref().map_or(0, |o| o.epoch + 1),
                };
                Trace::user(&e.name);
                let method = field(data, "method");
                if let Some(pk) = data.get("credential") {
                    Trace::reason("Регистрация ключа доступа не подтверждена");
                    ensure!(matches!(method, "" | "passkey"), INVALID);
                    let passkey = web(origin)?.finish_passkey_registration(
                        &serde_json::from_value(pk.clone())?,
                        e.registration.as_ref().context(INVALID)?,
                    )?;
                    new.keys.push(SavedKey {
                        created: now(),
                        name: String::new(),
                        origin: origin.into(),
                        key: passkey,
                    })
                } else {
                    // Dropping the OTP field must never implicitly opt out of TOTP.
                    ensure!(matches!(method, "" | "totp" | "password"), INVALID);
                    if method == "password" {
                        ensure!(data.get("otp").is_none(), "Выберите один способ входа");
                    } else {
                        new.last_step =
                            otp_step(&e.secret, &e.name, text(data, "otp")?, now() as u64, 0)?;
                        new.totp = Some(e.secret.clone());
                    }
                    Trace::reason("Пароль не прошёл проверку при настройке");
                    let value = text(data, "password")?;
                    ensure!(
                        (12..=256).contains(&value.len()),
                        "Пароль должен содержать от 12 до 256 байт"
                    );
                    new.password = Some(password(value, None).await?);
                }
                ensure!(e.recover == owner.is_some(), INVALID);
                self.db.save("owner", &new).await?;
                s.revoke();
                s.enrollment = None;
                owner = Some(new);
            }
            "login" => {
                let o = owner.as_mut().context(INVALID)?;
                ensure!(secure_eq(&o.name, field(data, "name")), INVALID);
                Trace::method(if o.totp.is_some() {
                    "Пароль и 2FA"
                } else {
                    "Пароль"
                });
                let step = o
                    .totp
                    .as_ref()
                    .map(|secret| {
                        otp_step(
                            secret,
                            &o.name,
                            field(data, "otp"),
                            now() as u64,
                            o.last_step,
                        )
                    })
                    .transpose()?;
                Trace::reason("Вход по паролю не настроен");
                let encoded = o.password.clone().context(INVALID)?;
                Trace::reason("Пароль не прошёл проверку");
                password(field(data, "password"), Some(encoded)).await?;
                if let Some(step) = step {
                    o.last_step = step;
                    self.db.save("owner", &o).await?;
                }
            }
            "key-start" => {
                let o = owner.as_ref().context(INVALID)?;
                let keys: Vec<_> = o
                    .keys
                    .iter()
                    .filter(|k| k.origin == origin)
                    .map(|k| k.key.clone())
                    .collect();
                ensure!(!keys.is_empty(), INVALID);
                let (options, auth) = web(origin)?.start_passkey_authentication(&keys)?;
                let ticket = random_token(32);
                self.inner.lock().await.challenges.insert(
                    digest(&ticket),
                    Challenge {
                        expires: now() + 120,
                        origin: origin.into(),
                        auth,
                    },
                );
                return Ok(json!({"ticket":ticket,"options":options}));
            }
            "key-login" => {
                let o = owner.as_mut().context(INVALID)?;
                let step = self
                    .inner
                    .lock()
                    .await
                    .challenges
                    .remove(&digest(text(data, "ticket")?))
                    .context(INVALID)?;
                ensure!(step.origin == origin && step.expires > now(), INVALID);
                let credential = serde_json::from_value(data["credential"].clone())?;
                let auth = web(origin)?.finish_passkey_authentication(&credential, &step.auth)?;
                let k = o
                    .keys
                    .iter_mut()
                    .find(|k| k.origin == origin && k.key.cred_id() == auth.cred_id())
                    .context(INVALID)?;
                k.key.update_credential(&auth);
                self.db.save("owner", &o).await?;
            }
            _ => bail!("Неизвестный способ входа"),
        }
        let owner = owner.context(INVALID)?;
        Trace::user(&owner.name);
        let (method, reason) = match action {
            "handoff" => (
                "Код перехода",
                "Адрес и одноразовый код перехода подтверждены",
            ),
            "key-login" => ("Passkey", "Ключ доступа подтверждён устройством"),
            "activate" if owner.password.is_none() => ("Passkey", "Владелец настроил ключ доступа"),
            "activate" if owner.totp.is_some() => {
                ("Пароль и 2FA", "Владелец настроил пароль и второй фактор")
            }
            "activate" => ("Пароль", "Владелец выбрал вход только по паролю"),
            _ if owner.totp.is_some() => ("Пароль и 2FA", "Пароль и одноразовый код подтверждены"),
            _ => ("Пароль", "Пароль подтверждён"),
        };
        Trace::method(method);
        Trace::reason(reason);
        self.create_session(origin, &owner.name, None, action == "handoff")
            .await
    }

    async fn create_session(
        &self,
        origin: &str,
        name: &str,
        member: Option<Uuid>,
        handoff: bool,
    ) -> Result<Value> {
        let token = random_token(32);
        let mut state = self.inner.lock().await;
        state.attempts.clear();
        if state.sessions.len() >= 32
            && let Some(key) = state
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.expires)
                .map(|(k, _)| k.clone())
        {
            state.sessions.remove(&key);
        }
        state.sessions.insert(
            digest(&token),
            Session {
                member,
                change: None,
                proof: None,
                pair_until: if handoff { now() + 120 } else { 0 },
                expires: now() + SESSION_SECS,
                owner: name.into(),
                cookie_hash: None,
                origin: origin.into(),
                revoked: watch::channel(false).0,
            },
        );
        drop(state);
        self.db
            .record(
                "security",
                Some((
                    "login",
                    if member.is_some() { "member" } else { "owner" },
                    "done",
                )),
                format!(
                    "{} · {name}",
                    if member.is_some() {
                        "Вход пользователя"
                    } else {
                        "Вход владельца"
                    }
                ),
            )
            .await?;
        let language = self.display_language(member).await;
        let mut info =
            json!({"token":token,"owner":name,"expires":now()+SESSION_SECS,"language":language});
        if let Some(id) = member {
            info["member"] = json!(id);
        }
        Ok(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const URL: &str = "http://localhost:8731";
    #[test]
    fn totp_rejects_reuse_and_stale_tokens() {
        let key = BASE32_NOPAD.encode(&[9; 20]);
        let code = totp(&key, "test").unwrap().generate(3000);
        assert!(otp_step(&key, "test", &code, 3000, 0).is_ok());
        assert!(otp_step(&key, "test", &code, 3000, 100).is_err());
        assert!(otp_step(&key, "test", &code, 3300, 0).is_err());
        assert!(web("https://192.0.2.1:8731").is_err());
        assert!(web(URL).is_ok());
    }
    #[tokio::test]
    async fn owner_language_survives_restart_and_recovery_without_accepting_stale_sessions()
    -> Result<()> {
        let home = tempfile::tempdir()?;
        let path = home.path().join("owner.db");
        let password = random_token(24);
        {
            let db = Store::open(&path)?;
            let auth = Auth::new(db.clone());
            let code = issue(&db, false).await?;
            let first = auth
                .handle("begin", URL, &json!({"name":"owner","code":code}), None)
                .await?;
            let info = auth
                .handle(
                    "activate",
                    URL,
                    &json!({"ticket":first["ticket"],"password":password,"method":"password"}),
                    None,
                )
                .await?;
            assert_eq!(info["language"], "en");
            let grant = auth
                .check(info["token"].as_str().unwrap(), URL, "")
                .await
                .unwrap();
            auth.save_language(&grant, &json!({"language":"RU-ru"}))
                .await?;
            auth.logout(&grant, false).await;
            assert!(
                auth.save_language(&grant, &json!({"language":"de"}))
                    .await
                    .is_err()
            );
        }
        let db = Store::open(&path)?;
        let auth = Auth::new(db.clone());
        let next = auth
            .handle(
                "login",
                URL,
                &json!({"name":"owner","password":password}),
                None,
            )
            .await?;
        assert_eq!(next["language"], "ru");
        let code = issue(&db, true).await?;
        let begin = auth
            .handle("begin", URL, &json!({"name":"renamed","code":code}), None)
            .await?;
        let fresh = auth
            .handle(
                "activate",
                URL,
                &json!({"ticket":begin["ticket"],"password":random_token(24),"method":"password"}),
                None,
            )
            .await?;
        assert_eq!(fresh["language"], "ru");
        assert!(
            auth.check(next["token"].as_str().unwrap(), URL, "")
                .await
                .is_none()
        );
        Ok(())
    }

    #[tokio::test]
    async fn one_time_setup_origin_binding_and_revocation() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("m.db"))?;
        let auth = Auth::new(db.clone());
        let code = issue(&db, false).await?;
        let first = json!({"name":"owner","code":code});
        let a = auth.handle("begin", URL, &first, None).await?;
        assert!(auth.handle("begin", URL, &first, None).await.is_err());
        let otp = totp(a["secret"].as_str().unwrap(), "owner")?.generate_current()?;
        let enroll = json!({"ticket":a["ticket"],"password":random_token(18),"otp":otp});
        let info = auth.handle("activate", URL, &enroll, None).await?;
        assert!(auth.handle("activate", URL, &enroll, None).await.is_err());
        assert!(issue(&db, false).await.is_err());
        let t = info["token"].as_str().unwrap();
        assert!(auth.check(t, "http://localhost:3000", "").await.is_none());
        let g = auth.check(t, URL, "").await.unwrap();
        auth.logout(&g, false).await;
        assert!(auth.check(t, URL, "").await.is_none());
        assert!(*g.revoked.borrow());
        Ok(())
    }
    #[tokio::test]
    async fn expired_sessions_and_transition_codes_stop_authorizing_requests_and_streams()
    -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("m.db"))?;
        let auth = Auth::new(db);
        let token = random_token(32);
        let (revoke, rx) = watch::channel(false);
        let key = digest(&token);
        let expired = Grant {
            member: None,
            owner: "owner".into(),
            key: key.clone(),
            origin: URL.into(),
            revoked: rx,
            expires: now() - 1,
        };
        {
            let mut state = auth.inner.lock().await;
            state.sessions.insert(
                key,
                Session {
                    member: None,
                    change: None,
                    proof: None,
                    pair_until: 0,
                    origin: URL.into(),
                    owner: "owner".into(),
                    cookie_hash: None,
                    expires: expired.expires,
                    revoked: revoke,
                },
            );
            state.handoff = Some((URL.into(), digest(&token), now() - 1));
        }
        tokio::time::timeout(std::time::Duration::from_secs(1), expired.ended()).await?;
        assert!(auth.check(&token, URL, "").await.is_none());
        assert_eq!(auth.status(URL).await?["handoff"], false);
        assert!(
            auth.handle("handoff", URL, &json!({"code":token}), None)
                .await
                .is_err()
        );
        assert!(auth.inner.lock().await.sessions.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn attempt_limit_expires_and_does_not_consume_a_valid_setup_code() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("m.db"))?;
        let auth = Auth::new(db.clone());
        let code = issue(&db, false).await?;
        let form = json!({"name":"owner","code":code});
        auth.inner.lock().await.attempts.extend([now(); 16]);
        assert!(
            auth.handle("begin", URL, &form, None)
                .await
                .unwrap_err()
                .to_string()
                .contains("Слишком много")
        );
        assert_eq!(auth.status(URL).await?["activation"], true);
        auth.inner.lock().await.prune(now() + 61);
        assert!(auth.handle("begin", URL, &form, None).await?["ticket"].is_string());
        assert_eq!(auth.status(URL).await?["activation"], false);
        Ok(())
    }
    #[tokio::test]
    async fn expired_setup_cannot_claim_owner() -> Result<()> {
        let d = tempfile::tempdir()?;
        let db = Store::open(&d.path().join("m.db"))?;
        let code = random_token(16);
        db.save(
            "activation",
            &Activation {
                hash: digest(&code),
                expires: now() - 1,
                recover: false,
            },
        )
        .await?;
        let a = Auth::new(db);
        assert!(
            a.handle("begin", URL, &json!({"name":"owner","code":code}), None)
                .await
                .is_err()
        );
        assert_eq!(a.status(URL).await?["registered"], false);
        Ok(())
    }
}
