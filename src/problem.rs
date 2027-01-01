//! A display message may change independently of the recovery action.
//! UI recovery hints and explicit pre-dispatch refusals are separate.
//! Neither replaces server-side permission or precondition checks.
use serde_json::{Value, json};

// These four refusals are emitted before dispatch or acquisition of the
// deployment lock. No other error can justify a new backup attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Busy {
    Project,
    Node,
    Agent,
    Channel,
}
impl Busy {
    fn code(self) -> &'static str {
        match self {
            Self::Project => "busy_project",
            Self::Node => "busy_node",
            Self::Agent => "busy_agent",
            Self::Channel => "busy_channel",
        }
    }

    fn message(self) -> crate::language::Msg {
        use crate::language::Msg;
        match self {
            Self::Project => Msg("server.busy.project"),
            Self::Node => Msg("server.busy.node"),
            Self::Agent => Msg("server.busy.agent"),
            Self::Channel => Msg("server.busy.channel"),
        }
    }

    fn legacy(text: &str) -> Option<Self> {
        // Only old, unclassified transport replies. Never inspect a rendered
        // message, an arbitrary local failure or a new message's arguments.
        match text {
            "Уже выполняется операция над проектом" => {
                Some(Self::Project)
            }
            "Узел занят" => Some(Self::Node),
            "Слишком много заданий на агенте" => Some(Self::Agent),
            "Канал агента занят" => Some(Self::Channel),
            _ => None,
        }
    }

    pub(crate) fn refused(error: &anyhow::Error) -> bool {
        // A later failure can have a busy inner cause. Never retry through it.
        let outer: &(dyn std::error::Error + Send + Sync + 'static) = error.as_ref();
        outer.is::<Self>()
    }
}

impl std::fmt::Display for Busy {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message().fmt(out)
    }
}
impl std::error::Error for Busy {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BackupStop {
    WindowClosed,
    Paused,
    ReviewRequired,
    Replaced,
}

impl BackupStop {
    pub fn message(self) -> crate::language::Msg {
        use crate::language::Msg;
        match self {
            Self::WindowClosed => Msg("server.schedule.expired"),
            Self::Paused => Msg("server.schedule.paused"),
            Self::ReviewRequired => Msg("server.schedule.review"),
            Self::Replaced => Msg("server.schedule.replaced"),
        }
    }
}

impl std::fmt::Display for BackupStop {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message().fmt(out)
    }
}
impl std::error::Error for BackupStop {}

// Only a matching local provider response can allow the registry pull
// loop to retry. An incoming presentation never reconstructs this type.
#[derive(Debug)]
pub(crate) struct RegistryUnavailable;
impl RegistryUnavailable {
    const MESSAGE: crate::language::Msg = crate::language::Msg("server.apps.registry_temporary");
}
impl std::fmt::Display for RegistryUnavailable {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Self::MESSAGE.fmt(out)
    }
}
impl std::error::Error for RegistryUnavailable {}

#[derive(Debug)]
pub(crate) struct NoReply(pub crate::language::Msg);
impl std::fmt::Display for NoReply {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(out)
    }
}
impl std::error::Error for NoReply {}

// These are the exact wire values returned by older executors or agents.
// A remote message cannot request suspension or invalidate local approval.
fn legacy(text: &str) -> Option<anyhow::Error> {
    use crate::language::Msg;
    let message = match text {
        "Окно запуска копии закончилось" => {
            return Some(BackupStop::WindowClosed.into());
        }
        "Нет ответа агента. Перед повтором проверьте состояние" => {
            Msg("server.agent.timeout")
        }
        "Связь с агентом потеряна" => Msg("server.agent.lost"),
        "Нет ответа исполнителя. Проверьте состояние инстанса" => {
            Msg("server.broker.reply")
        }
        "Проверьте состояние уже отправленного задания" => {
            Msg("server.operation.pending")
        }
        "early eof" | "unexpected end of file" => Msg("server.operation.no_reply"),
        _ => return Busy::legacy(text).map(Into::into),
    };
    Some(NoReply(message).into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Code(&'static str);

pub(crate) const BUILD_LOG: Code = Code("build_log");
pub(crate) const BACKUP_RECONFIRM: Code = Code("backup_reconfirm");
pub(crate) const HTTPS_PENDING: Code = Code("https_pending");
pub(crate) const LINUX_NAME: Code = Code("linux_name");
pub(crate) const NAME_TAKEN: Code = Code("linux_name_taken");
pub(crate) const UNKNOWN_OPERATION: Code = Code("unknown_operation");
pub(crate) const TASK_PENDING: Code = Code("task_pending");

/// Keep a local diagnostic chain behind a reviewed public message. Use this
/// only for terminal errors, never to wrap an admission or recovery signal.
#[derive(Debug)]
struct Diagnostic {
    label: crate::language::Text,
    cause: anyhow::Error,
}

impl crate::language::Msg {
    pub fn because(self, cause: impl Into<anyhow::Error>) -> anyhow::Error {
        self.presentation().because(cause)
    }
}
impl crate::language::Text {
    pub fn because(self, cause: impl Into<anyhow::Error>) -> anyhow::Error {
        Diagnostic {
            label: self,
            cause: cause.into(),
        }
        .into()
    }
}
impl std::fmt::Display for Diagnostic {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.label.fmt(out)
    }
}
impl std::error::Error for Diagnostic {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

#[derive(Debug)]
pub(crate) struct Problem {
    code: Code,
    text: Explanation,
}

#[derive(Debug)]
enum Explanation {
    Message(crate::language::Text),
    Original(String),
}

impl Code {
    pub fn describe(self, text: impl Into<String>) -> Problem {
        Problem {
            code: self,
            text: Explanation::Original(text.into()),
        }
    }
    pub fn localized(self, message: impl Into<crate::language::Text>) -> Problem {
        Problem {
            code: self,
            text: Explanation::Message(message.into()),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.text {
            Explanation::Original(text) => f.write_str(text),
            Explanation::Message(message) => message.fmt(f),
        }
    }
}
impl std::error::Error for Problem {}

pub(crate) fn code(error: &anyhow::Error) -> &'static str {
    let outer: &(dyn std::error::Error + Send + Sync + 'static) = error.as_ref();
    if let Some(busy) = outer.downcast_ref::<Busy>() {
        return busy.code();
    }
    if matches!(outer.downcast_ref(), Some(BackupStop::WindowClosed)) {
        return "backup_window_closed";
    }
    if outer.is::<NoReply>() {
        return "missing_reply";
    }
    error.downcast_ref::<Problem>().map_or("", |p| p.code.0)
}

// Only the outer publicly displayed error can contribute presentation
// fields. Never recover them from an inner cause or from rendered prose.
pub(crate) fn presentation(error: &anyhow::Error) -> Option<crate::language::Text> {
    let outer: &(dyn std::error::Error + Send + Sync + 'static) = error.as_ref();
    if outer.is::<RegistryUnavailable>() {
        return Some(RegistryUnavailable::MESSAGE.presentation());
    }
    if let Some(failure) = outer.downcast_ref::<crate::cleanup::Failure>() {
        return Some(failure.label().presentation());
    }
    if let Some(diagnostic) = outer.downcast_ref::<Diagnostic>() {
        return Some(diagnostic.label.clone());
    }
    if let Some(busy) = outer.downcast_ref::<Busy>() {
        return Some(busy.message().presentation());
    }
    if let Some(stop) = outer.downcast_ref::<BackupStop>() {
        return Some(stop.message().presentation());
    }
    if let Some(loss) = outer.downcast_ref::<NoReply>() {
        return Some(loss.0.presentation());
    }
    if let Some(Problem {
        text: Explanation::Message(message),
        ..
    }) = outer.downcast_ref::<Problem>()
    {
        return Some(message.clone());
    }
    if let Some(message) = outer.downcast_ref::<crate::language::Msg>() {
        return Some(message.presentation());
    }
    outer.downcast_ref::<crate::language::Text>().cloned()
}

/// Use only where the public message already includes the outer error.
/// Never serialize the error chain. Unknown text is opaque original evidence.
pub(crate) fn detail(error: &anyhow::Error) -> crate::language::Text {
    presentation(error).unwrap_or_else(|| crate::language::Text::original(error.to_string()))
}

// Use the existing limit even when transporting a structured explanation.
// A truncated string must never include its untruncated arguments.
pub(crate) fn short_detail(error: &anyhow::Error, limit: usize) -> crate::language::Text {
    let text = detail(error);
    let shown = error.to_string();
    if shown.chars().count() > limit {
        return crate::language::Text::original(shown.chars().take(limit).collect::<String>());
    }
    text
}

pub(crate) fn payload(error: &anyhow::Error, limit: usize) -> Value {
    let message = error.to_string();
    let mut chars = message.chars();
    let text: String = chars.by_ref().take(limit).collect();
    let mut body = json!({"error":text});
    if chars.next().is_none()
        && let Some(message) = presentation(error)
    {
        body["presentation"] = json!(message);
    }
    let hint = code(error);
    if !hint.is_empty() {
        body["code"] = json!(hint);
    }
    body
}

pub(crate) fn from_reply(body: &Value) -> Option<anyhow::Error> {
    Some(from_parts(
        body.get("error")?.as_str()?,
        body["code"].as_str().unwrap_or_default(),
        &body["presentation"],
    ))
}

pub(crate) fn executor_reply(error: &anyhow::Error) -> Value {
    let mut body = payload(error, 360);
    // Mark current unstructured errors so they never enter the legacy
    // admission path. A structured message already identifies a new peer.
    if body.get("code").is_none() && body.get("presentation").is_none() {
        body["code"] = json!("unclassified");
    }
    body
}

pub(crate) fn from_executor(body: &Value) -> Option<anyhow::Error> {
    let text = body.get("error")?.as_str()?;
    if body.as_object()?.len() == 1
        && let Some(error) = legacy(text)
    {
        return Some(error);
    }
    from_reply(body)
}

pub(crate) fn from_agent(text: &str, hint: &str, bytes: &[u8]) -> anyhow::Error {
    if hint.is_empty()
        && bytes.is_empty()
        && let Some(error) = legacy(text)
    {
        return error;
    }
    let display = match bytes.len() {
        1..=4096 => serde_json::from_slice(bytes).unwrap_or_default(),
        _ => Value::Null,
    };
    from_parts(text, hint, &display)
}

fn from_parts(text: &str, hint: &str, display: &Value) -> anyhow::Error {
    if hint == "backup_window_closed" {
        return BackupStop::WindowClosed.into();
    }
    if hint == "missing_reply" {
        return NoReply(crate::language::Msg("server.operation.no_reply")).into();
    }
    if let Some(busy) = [Busy::Project, Busy::Node, Busy::Agent, Busy::Channel]
        .into_iter()
        .find(|busy| busy.code() == hint)
    {
        return busy.into();
    }
    // Recovery hints have their own allowlist. A presentation cannot select
    // an action or override the error associated with a recovery code.
    if let Some(message) = crate::language::Text::from_server(display) {
        // An HTTPS label must have the matching machine hint and a
        // canonical public IP. Never infer the hint from localized text.
        if message.key == "server.network.https" {
            let valid = message.args["target"].as_str().is_some_and(|target| {
                target
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| crate::install::candidate(ip) && ip.to_string() == target)
            });
            return if hint == HTTPS_PENDING.0 && valid {
                HTTPS_PENDING.localized(message).into()
            } else {
                restore(text, hint)
            };
        }
        if hint.is_empty() {
            return message.into();
        }
        // Accept only the exact fixed labels associated with the existing
        // machine hint. A mismatched or future label leaves the hint intact.
        let code = match (hint, message.key) {
            ("unknown_operation", "server.account.operation") => UNKNOWN_OPERATION,
            ("backup_reconfirm", "server.backup.reconfirm") => BACKUP_RECONFIRM,
            (
                "build_log",
                "server.build.overlay"
                | "server.build.space"
                | "server.build.fetch"
                | "server.build.failed"
                | "server.build.timeout",
            ) => BUILD_LOG,
            ("linux_name", "server.ssh.nss_in_use" | "server.ssh.protected_account") => LINUX_NAME,
            (
                "linux_name_taken",
                "server.ssh.name_reserved"
                | "server.ssh.name_used"
                | "server.ssh.name_reused"
                | "server.ssh.gid_used",
            ) => NAME_TAKEN,
            _ => return restore(text, hint),
        };
        return code.localized(crate::language::Msg(message.key)).into();
    }
    restore(text, hint)
}

pub(crate) fn restore(text: &str, hint: &str) -> anyhow::Error {
    let code = [
        BUILD_LOG,
        BACKUP_RECONFIRM,
        HTTPS_PENDING,
        LINUX_NAME,
        NAME_TAKEN,
        UNKNOWN_OPERATION,
        TASK_PENDING,
    ]
    .into_iter()
    .find(|code| code.0 == hint);
    match code {
        Some(code) => code.describe(text).into(),
        None => anyhow::Error::msg(text.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn only_explicit_admission_denials_can_restart_a_backup() {
        for reason in [Busy::Project, Busy::Node, Busy::Agent, Busy::Channel] {
            let error = anyhow::Error::new(reason);
            for tag in ["en", "ru", "de"] {
                crate::language::resolve("panel", tag)
                    .scope(async {
                        let body = payload(&error, 360);
                        assert_eq!(body["code"], reason.code());
                        assert!(Busy::refused(&from_executor(&body).unwrap()));
                        let received = from_agent("unrelated", reason.code(), b"{}");
                        assert!(Busy::refused(&received));
                        assert_eq!(received.to_string(), error.to_string());
                        let lookalike = anyhow::Error::msg(error.to_string());
                        assert!(!Busy::refused(&lookalike));
                        assert!(!Busy::refused(
                            &from_reply(&json!({"error":error.to_string()})).unwrap()
                        ));
                        assert!(!Busy::refused(&from_agent(
                            &error.to_string(),
                            "unclassified",
                            b""
                        )));
                    })
                    .await;
            }
            let hidden = error.context(crate::broker::MissingMutationReply);
            assert!(!Busy::refused(&hidden));
            assert!(code(&hidden).is_empty());
        }
        let typed = crate::language::Msg("server.api.denied");
        let body = executor_reply(&typed.into());
        let shown = from_executor(&body).unwrap();
        assert_eq!(
            json!(presentation(&shown).unwrap()),
            json!(typed.presentation())
        );
        let old = "Узел занят";
        assert!(!Busy::refused(
            &from_executor(&executor_reply(&anyhow::anyhow!(old))).unwrap()
        ));
        assert!(Busy::refused(&from_agent(old, "", b"")));
        assert!(Busy::refused(
            &from_executor(&json!({"error":old})).unwrap()
        ));
        assert!(!Busy::refused(&from_agent(old, "", b"not a message")));
        for body in [
            json!({"error":old,"code":"unclassified"}),
            json!({"error":old,"presentation":{"key":"server.busy.node","args":{}}}),
            json!({"error":old,"unknown":true}),
            json!({"error":"Узел занят."}),
        ] {
            assert!(!Busy::refused(&from_executor(&body).unwrap()));
        }
    }

    #[tokio::test]
    async fn fixed_refusals_keep_their_reason_across_the_executor_and_agent() {
        for (code, key) in [
            (UNKNOWN_OPERATION, "server.account.operation"),
            (BACKUP_RECONFIRM, "server.backup.reconfirm"),
            (BUILD_LOG, "server.build.overlay"),
            (BUILD_LOG, "server.build.space"),
            (BUILD_LOG, "server.build.fetch"),
            (BUILD_LOG, "server.build.failed"),
            (BUILD_LOG, "server.build.timeout"),
            (LINUX_NAME, "server.ssh.nss_in_use"),
            (LINUX_NAME, "server.ssh.protected_account"),
            (NAME_TAKEN, "server.ssh.name_reserved"),
            (NAME_TAKEN, "server.ssh.name_reused"),
            (NAME_TAKEN, "server.ssh.name_used"),
            (NAME_TAKEN, "server.ssh.gid_used"),
        ] {
            let msg = crate::language::Msg(key);
            let first = anyhow::Error::new(code.localized(msg));
            let body = executor_reply(&first);
            let at_node = from_executor(&body).unwrap();
            let data = serde_json::to_vec(&presentation(&at_node).unwrap()).unwrap();
            let at_hub = from_agent(&at_node.to_string(), super::code(&at_node), &data);
            assert_eq!(super::code(&at_hub), code.0);
            for tag in ["en", "ru", "de"] {
                crate::language::resolve("panel", tag)
                    .scope(async {
                        assert_eq!(at_hub.to_string(), msg.to_string());
                        assert!(!at_hub.to_string().contains("L-"));
                    })
                    .await;
            }
            let mismatch = from_agent("old", "task_pending", &data);
            assert_eq!(mismatch.to_string(), "old");
            assert_eq!(super::code(&mismatch), "task_pending");
            assert!(presentation(&mismatch).is_none());
        }
    }

    #[tokio::test]
    async fn pending_https_keeps_the_same_public_address_and_requires_its_own_code() {
        let target = "1.1.1.1";
        let label = crate::language::Text {
            key: "server.network.https",
            args: json!({"target":target}),
        };
        let native: anyhow::Error = HTTPS_PENDING.localized(label.clone()).into();
        let reply = executor_reply(&native);
        assert_eq!(reply["code"], "https_pending");
        let displayed = from_executor(&reply).unwrap();
        let remote = from_agent(
            &displayed.to_string(),
            code(&displayed),
            &serde_json::to_vec(&reply["presentation"]).unwrap(),
        );
        for tag in ["en", "ru", "de"] {
            let locale = crate::language::resolve("panel", tag);
            locale
                .scope(async {
                    assert_eq!(remote.to_string(), label.render(locale));
                    assert!(remote.to_string().contains(target));
                    assert_eq!(code(&remote), "https_pending");
                })
                .await;
        }
        let truncated = payload(&native, 4);
        assert_eq!(truncated["code"], "https_pending");
        assert!(truncated.get("presentation").is_none());
        let mismatch = from_parts("legacy", "task_pending", &reply["presentation"]);
        assert_eq!(code(&mismatch), "task_pending");
        assert_eq!(mismatch.to_string(), "legacy");
        assert!(presentation(&mismatch).is_none());
        for invalid in [
            json!({"target":"127.0.0.1"}),
            json!({"target":"10.0.0.1"}),
            json!({"target":"https://example.test/secret"}),
            json!({"target":target,"key":"secret"}),
            json!({"target":false}),
            json!({}),
        ] {
            let error = from_parts(
                "legacy",
                "https_pending",
                &json!({"key":label.key,"args":invalid}),
            );
            assert_eq!(code(&error), "https_pending");
            assert!(presentation(&error).is_none());
            assert_eq!(error.to_string(), "legacy");
        }
        let no_hint = from_parts("old", "", &reply["presentation"]);
        assert_eq!(code(&no_hint), "");
        assert!(presentation(&no_hint).is_none());
        let mismatch = from_parts(
            "legacy",
            "https_pending",
            &json!({"key":"server.network.stopped","args":{}}),
        );
        assert_eq!(code(&mismatch), "https_pending");
        assert_eq!(mismatch.to_string(), "legacy");
        assert!(presentation(&mismatch).is_none());
    }

    #[test]
    fn peers_cannot_supply_a_recovery_hint_through_presentation() {
        let display = json!({"key":"server.api.denied","args":{}});
        let err = from_parts("legacy", "unknown_operation", &display);
        assert_eq!(code(&err), "unknown_operation");
        assert_eq!(err.to_string(), "legacy");
        for bad in [
            Value::Null,
            json!({"key":"server.future.unknown","args":{}}),
            json!({"key":"action.cancel","args":{}}),
            json!({"key":"server.api.denied","args":{"target":"untrusted"}}),
            json!({"key":"server.api.denied","args":{},"code":"backup_reconfirm"}),
        ] {
            let error = from_parts("legacy", "", &bad);
            assert_eq!(error.to_string(), "legacy");
            assert_eq!(code(&error), "");
            assert!(presentation(&error).is_none());
        }
    }

    #[test]
    fn only_a_complete_outer_message_can_be_reformatted() {
        let message = crate::language::Msg("server.api.denied");
        let text = message.to_string();
        let err = anyhow::Error::new(message);
        let full = payload(&err, 400);
        assert_eq!(full["error"], text);
        assert_eq!(full["presentation"], json!(message.presentation()));
        assert_eq!(payload(&err, 1), json!({"error":"Y"}));
        let detailed = message.because(anyhow::anyhow!("internal-only"));
        assert_eq!(payload(&detailed, 400), full);
        assert!(detailed.chain().any(|e| e.to_string() == "internal-only"));
        let outer = detailed.context("Public reason");
        assert_eq!(payload(&outer, 400), json!({"error":"Public reason"}));
        let hidden = err.context("Public reason");
        assert_eq!(payload(&hidden, 400), json!({"error":"Public reason"}));
        assert_eq!(
            payload(&anyhow::Error::msg(text.clone()), 400),
            json!({"error":text})
        );
    }

    #[test]
    fn only_known_hints_cross_process_boundaries() {
        for kind in [
            BUILD_LOG,
            BACKUP_RECONFIRM,
            HTTPS_PENDING,
            LINUX_NAME,
            NAME_TAKEN,
            UNKNOWN_OPERATION,
            TASK_PENDING,
        ] {
            for text in [
                "Check the destination",
                "Проверьте назначение",
                "Ziel prüfen",
            ] {
                let err = anyhow::Error::new(kind.describe(text));
                let body = payload(&err, 400);
                let next = restore(
                    body["error"].as_str().unwrap(),
                    body["code"].as_str().unwrap(),
                );
                assert_eq!(next.to_string(), text);
                assert_eq!(code(&next), kind.0);
            }
        }
        for hint in ["", "future_action", "task_pending\n"] {
            let error = restore("Проверьте состояние уже отправленного задания", hint);
            assert_eq!(code(&error), "");
            assert_eq!(payload(&error, 4), json!({"error":"Пров"}));
        }
    }
}
