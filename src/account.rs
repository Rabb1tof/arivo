//! Changes to the owner's authenticators require fresh, session-bound proof.
//! A login challenge, another browser tab, or a stale confirmation cannot commit a change.
use super::*;

const EXPIRED: Msg = Msg("server.account.expired");
const WRONG: Msg = Msg("server.account.proof");
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Action {
    Password,
    TotpOn,
    TotpOff,
    KeyAdd,
    KeyRemove,
}

enum Draft {
    Password,
    TotpOn(String),
    TotpOff,
    KeyAdd(PasskeyRegistration),
    KeyRemove(String),
}

pub(super) struct Change {
    ticket: String,
    expires: i64,
    epoch: u64,
    draft: Draft,
    tries: u8,
}

pub(super) struct Proof {
    ticket: String,
    expires: i64,
    intent: Action,
    target: String,
    auth: PasskeyAuthentication,
}

impl SavedKey {
    fn public_id(&self) -> String {
        digest(self.key.cred_id().as_slice())
    }
}

impl Owner {
    fn can_pair(&self, origin: &str, session: &Session) -> bool {
        // A one-time domain handoff is already an owner proof. Its only
        // exception is binding the first key on an otherwise inaccessible origin.
        self.password.is_none()
            && !self.keys.iter().any(|k| k.origin == origin)
            && session.pair_until > now()
            && web(origin).is_ok()
    }
    fn info(&self, origin: &str, session: &Session) -> Value {
        let keys = self
            .keys
            .iter()
            .enumerate()
            .map(|(i, k)| {
                let mut view = json!({"id":k.public_id(),"origin":k.origin,"name":k.name,
                "created":k.created,"here":k.origin==origin});
                if k.name.is_empty() {
                    let name = crate::language::Text {
                        key: "server.account.passkey",
                        args: json!({"index":(i+1).to_string()}),
                    };
                    view["name"] = json!(name.to_string());
                    view["presentation"] = json!(name);
                }
                view
            })
            .collect::<Vec<_>>();
        json!({"password":self.password.is_some(),"totp":self.totp.is_some(),
            "passkey":web(origin).is_ok(),"keys":keys,"pair":self.can_pair(origin,session)})
    }

    fn validate_change(&self, action: Action, origin: &str, target: &str) -> Result<()> {
        match action {
            Action::Password => {}
            Action::TotpOn => {
                ensure!(self.password.is_some(), Msg("server.account.set_password"));
                ensure!(self.totp.is_none(), Msg("server.account.factor_on"));
            }
            Action::TotpOff => ensure!(self.totp.is_some(), Msg("server.account.factor_off")),
            Action::KeyAdd => {
                web(origin)?;
                ensure!(self.keys.len() < 10, Msg("server.account.limit"));
            }
            Action::KeyRemove => {
                ensure!(
                    self.keys.iter().any(|k| k.public_id() == target),
                    Msg("server.account.missing")
                );
                ensure!(
                    self.password.is_some()
                        || self
                            .keys
                            .iter()
                            .any(|k| k.origin == origin && k.public_id() != target),
                    Msg("server.account.another")
                );
            }
        }
        Ok(())
    }
}

pub(super) fn factor(name: &str) -> Result<(String, String)> {
    let mut bytes = [0u8; 20];
    OsRng.fill_bytes(&mut bytes);
    let secret = BASE32_NOPAD.encode(&bytes);
    let uri = totp(&secret, name)?.get_url();
    let qr = qrcode::QrCode::new(uri.as_bytes())?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(196, 196)
        .build();
    Ok((secret, STANDARD.encode(qr)))
}

impl Auth {
    pub(super) async fn account(
        &self,
        action: &str,
        origin: &str,
        data: &Value,
        g: &Grant,
    ) -> Result<Value> {
        ensure!(
            origin == g.origin && !*g.revoked.borrow() && g.expires > now(),
            EXPIRED
        );
        let mut owner = self.db.load::<Owner>("owner").await?.ok_or(EXPIRED)?;
        ensure!(owner.name == g.owner, EXPIRED);
        {
            let mut s = self.inner.lock().await;
            s.prune(now());
            let session = s.sessions.get(&g.key).ok_or(EXPIRED)?;
            ensure!(
                session.origin == origin && session.owner == owner.name,
                EXPIRED
            );
            if action == "account" {
                return Ok(owner.info(origin, session));
            }
            ensure!(s.change_failures.len() < 10, Msg("server.account.attempts"));
        }
        Trace::user(&owner.name);
        Trace::known_method(Msg("server.trace.account"));
        Trace::known_reason(Msg("server.trace.proof"));
        let result = if action == "account-save" {
            self.commit_change(owner, g, data).await
        } else {
            self.verify_change(&mut owner, g, action, data).await
        };
        if result.is_err() {
            self.inner.lock().await.change_failures.push_back(now());
            let _ = self
                .db
                .record_text(
                    "security",
                    Some(("account", "change", "failed")),
                    Msg("server.audit.rejected"),
                )
                .await;
        }
        result
    }

    async fn verify_change(
        &self,
        o: &mut Owner,
        g: &Grant,
        command: &str,
        data: &Value,
    ) -> Result<Value> {
        let action: Action = serde_json::from_value(data["intent"].clone())
            .map_err(|error| Msg("server.account.choose").because(error))?;
        let target = field(data, "key_id");
        let origin = &g.origin;
        o.validate_change(action, origin, target)?;
        if command == "account-challenge" {
            let keys = o
                .keys
                .iter()
                .filter(|k| {
                    k.origin == *origin && (action != Action::KeyRemove || k.public_id() != target)
                })
                .map(|k| k.key.clone())
                .collect::<Vec<_>>();
            ensure!(!keys.is_empty(), Msg("server.account.other_sign_in"));
            let (options, auth) = web(origin)?.start_passkey_authentication(&keys)?;
            let ticket = random_token(32);
            let mut s = self.inner.lock().await;
            let session = s.sessions.get_mut(&g.key).ok_or(EXPIRED)?;
            session.change = None;
            session.proof = Some(Proof {
                ticket: digest(&ticket),
                expires: now() + 120,
                intent: action,
                target: target.into(),
                auth,
            });
            return Ok(json!({"ticket":ticket,"options":options}));
        }
        ensure!(command == "account-verify", Msg("server.account.operation"));
        let (proof, can_pair) = {
            let mut state = self.inner.lock().await;
            let session = state.sessions.get_mut(&g.key).ok_or(EXPIRED)?;
            session.change = None;
            (session.proof.take(), o.can_pair(origin, session))
        };
        if let Some(pk) = data.get("credential") {
            let proof = proof.ok_or(EXPIRED)?;
            ensure!(
                proof.expires > now()
                    && action == proof.intent
                    && target == proof.target
                    && secure_eq(&proof.ticket, &digest(text(data, "ticket")?)),
                EXPIRED
            );
            let auth = web(origin)?
                .finish_passkey_authentication(
                    &serde_json::from_value(pk.clone()).map_err(|error| WRONG.because(error))?,
                    &proof.auth,
                )
                .map_err(|error| WRONG.because(error))?;
            let key = o
                .keys
                .iter_mut()
                .find(|k| k.origin == *origin && k.key.cred_id() == auth.cred_id())
                .ok_or(WRONG)?;
            ensure!(
                action != Action::KeyRemove || key.public_id() != target,
                Msg("server.account.other_confirm")
            );
            key.key.update_credential(&auth);
            self.db.save("owner", o).await?;
        } else if !(action == Action::KeyAdd && can_pair && data["handoff"] == true) {
            let hash = o.password.clone().ok_or(WRONG)?;
            password(field(data, "password"), Some(hash))
                .await
                .map_err(|error| WRONG.because(error))?;
            if let Some(secret) = o.totp.as_ref() {
                o.last_step = otp_step(
                    secret,
                    &o.name,
                    field(data, "otp"),
                    now() as u64,
                    o.last_step,
                )
                .map_err(|error| WRONG.because(error))?;
                self.db.save("owner", o).await?;
            }
        }
        let ticket = random_token(32);
        let mut response = json!({"ticket":ticket});
        let draft = match action {
            Action::Password => Draft::Password,
            Action::TotpOff => Draft::TotpOff,
            Action::TotpOn => {
                let (secret, qr) = factor(&o.name)?;
                response["secret"] = json!(secret);
                response["qr"] = json!(qr);
                Draft::TotpOn(secret)
            }
            Action::KeyAdd => {
                let exclude = o.keys.iter().map(|k| k.key.cred_id().clone()).collect();
                let (options, state) = web(origin)?.start_passkey_registration(
                    o.id,
                    &o.name,
                    &o.name,
                    Some(exclude),
                )?;
                response["options"] = json!(options);
                Draft::KeyAdd(state)
            }
            Action::KeyRemove => Draft::KeyRemove(target.to_owned()),
        };
        let mut state = self.inner.lock().await;
        let session = state.sessions.get_mut(&g.key).ok_or(EXPIRED)?;
        ensure!(session.expires > now(), EXPIRED);
        session.change = Some(Change {
            ticket: digest(&ticket),
            expires: now() + 300,
            epoch: o.epoch,
            draft,
            tries: 0,
        });
        Ok(response)
    }

    async fn commit_change(&self, mut owner: Owner, g: &Grant, data: &Value) -> Result<Value> {
        let hash = digest(text(data, "ticket")?);
        let mut s = self.inner.lock().await;
        let session = s.sessions.get_mut(&g.key).ok_or(EXPIRED)?;
        let change = session.change.as_mut().ok_or(EXPIRED)?;
        ensure!(
            session.expires > now()
                && change.expires > now()
                && change.tries < 5
                && owner.epoch == change.epoch
                && secure_eq(&hash, &change.ticket),
            EXPIRED
        );
        change.tries += 1;
        let message = match &change.draft {
            Draft::Password => {
                let next = field(data, "new_password");
                ensure!(
                    (12..=256).contains(&next.len()),
                    Msg("server.account.password_bytes")
                );
                ensure!(
                    next == field(data, "repeat"),
                    Msg("server.account.password_match")
                );
                owner.password = Some(password(next, None).await?);
                Msg("server.audit.password")
            }
            Draft::TotpOn(secret) => {
                owner.last_step =
                    otp_step(secret, &owner.name, field(data, "otp"), now() as u64, 0)
                        .map_err(|error| Msg("server.account.new_code").because(error))?;
                owner.totp = Some(secret.clone());
                Msg("server.audit.totp_on")
            }
            Draft::TotpOff => {
                ensure!(data["confirm"] == true, Msg("server.account.disable"));
                owner.totp = None;
                owner.last_step = 0;
                Msg("server.audit.totp_off")
            }
            Draft::KeyAdd(reg) => {
                let name = field(data, "label").trim();
                ensure!(
                    name.chars().count() <= 48 && !name.chars().any(|c| c.is_control()),
                    Msg("server.account.key_name")
                );
                let key = web(&g.origin)?
                    .finish_passkey_registration(
                        &serde_json::from_value(data["credential"].clone())
                            .map_err(|error| Msg("server.account.confirm_device").because(error))?,
                        reg,
                    )
                    .map_err(|error| Msg("server.account.register").because(error))?;
                ensure!(
                    !owner.keys.iter().any(|v| v.key.cred_id() == key.cred_id()),
                    Msg("server.account.registered")
                );
                owner.keys.push(SavedKey {
                    origin: g.origin.clone(),
                    name: name.into(),
                    created: now(),
                    key,
                });
                Msg("server.audit.key_add")
            }
            Draft::KeyRemove(id) => {
                ensure!(
                    data["confirm"] == true && field(data, "key_id") == id,
                    Msg("server.account.remove_key")
                );
                owner.validate_change(Action::KeyRemove, &g.origin, id)?;
                owner.keys.retain(|v| &v.public_id() != id);
                Msg("server.audit.key_remove")
            }
        };
        ensure!(
            owner.password.is_some() || owner.keys.iter().any(|k| k.origin == g.origin),
            Msg("server.account.method")
        );
        ensure!(
            owner.totp.is_none() || owner.password.is_some(),
            Msg("server.account.factor_password")
        );
        ensure!(session.expires > now() && change.expires > now(), EXPIRED);
        owner.epoch = owner
            .epoch
            .checked_add(1)
            .ok_or(Msg("server.account.update"))?;
        self.db
            .run(move |c| {
                let tx = c.transaction()?;
                put(&tx, "owner", &owner)?;
                tx.execute("DELETE FROM kv WHERE k='activation'", [])?;
                tx.commit()?;
                Ok(())
            })
            .await?;
        let mut keep = s.sessions.remove(&g.key).ok_or(EXPIRED)?;
        keep.change = None;
        keep.proof = None;
        keep.pair_until = 0;
        s.revoke();
        s.enrollment = None;
        s.sessions.insert(g.key.clone(), keep);
        drop(s);
        Trace::known_reason(Msg("server.trace.changed"));
        let _ = self
            .db
            .record_text("security", Some(("account", "change", "done")), message)
            .await;
        Ok(json!({"ok":true,"message":message,"presentation":message.presentation()}))
    }
}
