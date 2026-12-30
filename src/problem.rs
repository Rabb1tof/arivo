//! A display message may change independently of the recovery action.
//! These hints select UI paths only. The normal server checks still apply.
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Code(&'static str);

pub(crate) const BUILD_LOG: Code = Code("build_log");
pub(crate) const BACKUP_RECONFIRM: Code = Code("backup_reconfirm");
pub(crate) const HTTPS_PENDING: Code = Code("https_pending");
pub(crate) const LINUX_NAME: Code = Code("linux_name");
pub(crate) const NAME_TAKEN: Code = Code("linux_name_taken");
pub(crate) const UNKNOWN_OPERATION: Code = Code("unknown_operation");
pub(crate) const TASK_PENDING: Code = Code("task_pending");

#[derive(Debug)]
pub(crate) struct Problem {
    code: Code,
    text: String,
}

impl Code {
    pub fn describe(self, text: impl Into<String>) -> Problem {
        Problem {
            code: self,
            text: text.into(),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}
impl std::error::Error for Problem {}

pub(crate) fn code(error: &anyhow::Error) -> &'static str {
    error.downcast_ref::<Problem>().map_or("", |p| p.code.0)
}

pub(crate) fn payload(error: &anyhow::Error, limit: usize) -> Value {
    let mut body = json!({"error":error.to_string().chars().take(limit).collect::<String>()});
    let hint = code(error);
    if !hint.is_empty() {
        body["code"] = json!(hint);
    }
    body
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
