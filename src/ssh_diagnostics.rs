//! Evaluate local facts without opening a connection, guessing credentials
//! or forwarding raw authentication logs.
use crate::{
    broker::{output, program, security_event, ssh_journal},
    runtime,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{net::IpAddr, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    user: String,
    address: IpAddr,
    local_address: Option<IpAddr>,
    port: u16,
}
impl Query {
    fn criteria(&self) -> Result<String> {
        ensure!(
            self.port > 0
                && self.user.len() <= 64
                && !self.user.starts_with(['-', '.'])
                && !self.user.is_empty()
                && self
                    .user
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c)),
            "Проверьте логин Linux и порт"
        );
        let mut args = format!(
            "user={},host={},addr={},lport={}",
            self.user, self.address, self.address, self.port
        );
        if let Some(local) = self.local_address {
            ensure!(
                local.is_ipv4() == self.address.is_ipv4(),
                "Адрес клиента и адрес сервера должны использовать одну версию IP"
            );
            args.push_str(&format!(",laddr={local}"));
        }
        Ok(args)
    }
}

fn assess(query: &Query, raw: &str, shell: &str, password: &str) -> Value {
    let values = |key: &str| {
        raw.lines()
            .filter_map(|line| line.split_once(' '))
            .filter_map(|(name, v)| (name == key).then_some(v))
            .flat_map(str::split_ascii_whitespace)
            .collect::<Vec<_>>()
    };
    let yes = |key: &str| values(key).contains(&"yes");
    let mut findings = Vec::new();
    let mut check =
        |state: &str, message: &str| findings.push(json!({"state":state,"message":message}));
    if matches!(
        shell.rsplit('/').next(),
        Some("nologin" | "false" | "sync" | "shutdown" | "halt" | "")
    ) {
        check(
            "blocked",
            "Для этой записи отключена интерактивная оболочка. Проверьте назначение пользователя Linux.",
        );
    }
    let ports = values("port");
    if !ports.is_empty() && !ports.contains(&query.port.to_string().as_str()) {
        check(
            "review",
            "Порт не указан в конфигурации sshd. Проверьте также системный сокет и перенаправление портов.",
        );
    }
    let blocked = values("denyusers");
    let allowed = values("allowusers");
    if blocked.contains(&query.user.as_str()) {
        check("blocked", "В DenyUsers есть явный запрет для этого логина.");
    } else if !allowed.is_empty()
        && !allowed.contains(&query.user.as_str())
        && allowed
            .iter()
            .all(|v| !v.contains(['*', '?', '!', '@', ',']))
    {
        check(
            "blocked",
            "Логин отсутствует в списке AllowUsers. Проверьте правила для пользователя.",
        );
    } else if !blocked.is_empty() || !allowed.is_empty() {
        check(
            "review",
            "Проверьте шаблоны пользователей и адресов в AllowUsers и DenyUsers.",
        );
    }
    if !values("allowgroups").is_empty() || !values("denygroups").is_empty() {
        check(
            "review",
            "Нужна сверка групп Linux с ограничениями AllowGroups и DenyGroups.",
        );
    }
    if query.user == "root" {
        match values("permitrootlogin").first() {
            Some(&"no") => check("blocked", "Для root доступ по SSH отключён."),
            Some(&"yes") => {}
            _ => check(
                "review",
                "Для root действуют дополнительные ограничения на способ входа.",
            ),
        }
    }
    if !yes("pubkeyauthentication") {
        check(
            "method",
            "Обычный вход по ключу отключён в правилах OpenSSH.",
        );
    }
    if !yes("passwordauthentication") {
        check(
            "method",
            "Вход методом «пароль» выключен в SSH. Отдельно могут действовать запросы PAM.",
        );
    } else if matches!(password, "L" | "NP") {
        check(
            "method",
            "Пароль Linux заблокирован или не задан. Разрешение SSH само по себе не задаёт пароль.",
        );
    } else if password != "P" {
        check("review", "Состояние пароля Linux проверить не удалось.");
    }
    let methods = values("authenticationmethods").join(" ");
    if !matches!(methods.as_str(), "" | "any") {
        check(
            "review",
            "Действуют требования к сочетанию способов входа. Одного ключа или пароля может быть недостаточно.",
        );
    }
    json!({"findings":findings,"key":yes("pubkeyauthentication"),"password":yes("passwordauthentication"),
      "interactive":yes("kbdinteractiveauthentication"),"requirements":methods,
      "user":query.user,"address":query.address,"port":query.port,"local_address":query.local_address})
}

fn recent(raw: &[u8], q: &Query) -> Vec<Value> {
    let source = q.address.to_string();
    raw.split(|b|*b==b'\n').filter_map(|row|security_event("ssh", row))
        .filter(|row|row["login"]==q.user && row["ip"]==source)
        // The port in OpenSSH's 'from ... port' message is the client's
        // ephemeral port. It cannot confirm which listener received the call.
        .map(|r|json!({"time":r["ts"],"method":r["method"],"reason":r["reason"],"outcome":r["outcome"]}))
        .take(10).collect()
}

pub async fn inspect(data: &Value) -> Result<Value> {
    let q: Query = serde_json::from_value(data.clone())
        .context("Укажите логин, IP-адрес клиента и порт SSH на сервере")?;
    let criteria = q.criteria()?;
    let accounts = String::from_utf8(runtime::read_limited(
        Path::new("/etc/passwd"),
        1024 * 1024,
    )?)?;
    let shell = accounts
        .lines()
        .find(|line| line.split(':').next() == Some(&q.user))
        .and_then(|line| line.split(':').nth(6))
        .context("В локальных записях Linux нет такого логина")?;
    let mut cmd = program("/usr/sbin/sshd");
    cmd.args(["-T", "-C", &criteria]);
    let mut passwd = program("/usr/bin/passwd");
    passwd.args(["--status", "--", &q.user]);
    let mut journal = ssh_journal(500, "-24h", "MESSAGE");
    let (effective, password, history) = tokio::join!(
        output(&mut cmd, 5, 256 * 1024),
        output(&mut passwd, 4, 8192),
        output(&mut journal, 5, 2 * 1024 * 1024)
    );
    let raw = String::from_utf8(effective.context(
        "Проверить правила OpenSSH не удалось. Проверьте службу и конфигурацию сервера",
    )?)?;
    let state = password
        .as_deref()
        .ok()
        .and_then(|p| std::str::from_utf8(p).ok())
        .and_then(|s| s.split_ascii_whitespace().nth(1))
        .unwrap_or("");
    let mut reply = assess(&q, &raw, shell, state);
    reply["events"] = json!(history.ok().map(|bytes| recent(&bytes, &q)));
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn query() -> Query {
        Query {
            user: "alice".into(),
            address: "192.0.2.1".parse().unwrap(),
            local_address: None,
            port: 2222,
        }
    }
    #[test]
    fn validates_matching_context() {
        let mut q = query();
        assert_eq!(
            q.criteria().unwrap(),
            "user=alice,host=192.0.2.1,addr=192.0.2.1,lport=2222"
        );
        q.user = "bob,user=another".into();
        assert!(q.criteria().is_err());
        q.user = "bob".into();
        q.local_address = Some("::1".parse().unwrap());
        assert!(q.criteria().is_err());
    }
    #[test]
    fn distinguishes_partial_rules_and_restrictions() {
        let q = query();
        let reply = assess(
            &q,
            "port 22\ndenyusers alice\npasswordauthentication yes\npubkeyauthentication yes\n",
            "/usr/sbin/nologin",
            "L",
        );
        let checks = reply["findings"].as_array().unwrap();
        assert_eq!(checks.iter().filter(|v| v["state"] == "blocked").count(), 2);
        assert!(checks.iter().any(|v| v["state"] == "method"));
        let indirect = assess(&q, "port 2222\nallowusers a*@192.0.2.1\n", "/bin/bash", "P");
        assert!(
            !indirect["findings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["state"] == "blocked")
        );
    }
    #[test]
    fn diagnostics_keep_the_ten_newest_relevant_rows() {
        let raw = (1..=25)
            .rev()
            .map(|i| {
                json!({
                    "MESSAGE":"Accepted password for alice from 192.0.2.1 port 5022 ssh2",
                    "__REALTIME_TIMESTAMP":(i * 1_000_000).to_string()
                })
                .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let rows = recent(raw.as_bytes(), &query());
        assert_eq!(rows.len(), 10);
        assert_eq!(rows[0]["time"], 25);
        assert_eq!(rows[9]["time"], 16);
    }

    #[test]
    fn only_returns_sanitized_events_for_this_source_and_login() {
        let lines = [
            "Failed password for alice from 192.0.2.1 port 5012 ssh2",
            "Failed password for alice from 192.0.2.2 port 5012 ssh2",
            "Failed password for bob from 192.0.2.1 port 5012 ssh2",
        ]
        .map(|m| json!({"MESSAGE":m,"__REALTIME_TIMESTAMP":"1234567890000"}).to_string())
        .join("\n");
        let rows = recent(lines.as_bytes(), &query());
        assert_eq!(rows.len(), 1);
        assert!(rows[0].get("message").is_none());
        assert!(rows[0].get("port").is_none());
    }
}
