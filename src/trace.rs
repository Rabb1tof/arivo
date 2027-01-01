//! Request metadata for audit rows. Never record request bodies, tokens, raw
//! user agents or an untrusted forwarding header. The web peer may be a tunnel.
use crate::language::Msg;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, net::IpAddr};

tokio::task_local! { static REQUEST: RefCell<Trace>; }

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Trace {
    pub ip: Option<IpAddr>,
    pub login: Option<String>,
    pub client: Option<String>,
    pub method: Option<String>,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_key: Option<String>,
    #[serde(skip)]
    pub(crate) port_reason: Option<crate::language::Text>,
}

// Only the already public single-port explanations are eligible for
// the journal. Keep the port a decimal identifier in every language.
fn safe_port(text: &crate::language::Text) -> bool {
    matches!(
        text.key,
        "server.checks.reserved"
            | "server.checks.assigned"
            | "server.checks.arivo"
            | "server.checks.owner"
            | "server.checks.configured"
            | "server.checks.public_busy"
            | "server.checks.busy"
            | "server.checks.app_busy"
    ) && text.args.as_object().is_some_and(|v| v.len() == 1)
        && text.args["port"]
            .as_str()
            .is_some_and(|s| s.parse::<u16>().is_ok_and(|p| p.to_string() == s))
}

pub(crate) fn port_reason(value: &serde_json::Value) -> Option<crate::language::Text> {
    crate::language::Text::from_server(value).filter(safe_port)
}
// Original non-sensitive fixed reasons, identified at their source. A
// formatting argument or an arbitrary upstream detail is never accepted.
fn safe_failure(key: &str) -> bool {
    matches!(
        key,
        "server.broker.install"
            | "server.gateway.route_changed"
            | "server.gateway.tls_sni"
            | "server.gateway.ports_busy"
            | "server.gateway.server_changed"
            | "server.gateway.site_failed"
            | "server.gateway.test_ca"
            | "server.gateway.pending"
            | "server.gateway.recovery_error"
            | "server.gateway.external_redirect"
            | "server.gateway.not_here"
            | "server.gateway.route_disabled"
            | "server.gateway.external_tls"
            | "server.gateway.local_cert"
            | "server.gateway.cert_valid"
            | "server.gateway.dns_slow"
            | "server.gateway.dns_failed"
            | "server.gateway.dns_missing"
            | "server.gateway.dns_private"
            | "server.ops.no_restart"
            | "server.ops.restart_blocked"
            | "server.ops.service_missing"
            | "server.ops.instance_page"
            | "server.ops.compose_changed"
            | "server.ops.compose_validation"
            | "server.job.running"
            | "server.deploy.domains"
            | "server.deploy.duplicate"
            | "server.deploy.domain_taken"
            | "server.deploy.missing"
            | "server.deploy.exists"
            | "server.deploy.confirm_removal"
            | "server.deploy.data"
            | "server.deploy.remove_changed"
            | "server.deploy.stopped_child"
            | "server.deploy.only_instance"
            | "server.deploy.proxy"
            | "server.deploy.confirm_direct"
            | "server.deploy.build_failed"
            | "server.deploy.service_failed"
            | "server.deploy.restore_failed"
            | "server.deploy.space"
            | "server.build.overlay"
            | "server.build.space"
            | "server.build.fetch"
            | "server.build.failed"
            | "server.build.timeout"
            | "server.broker.connect"
            | "server.team.domain"
    )
}

impl Trace {
    pub fn from_peer(ip: Option<IpAddr>, agent: &str) -> Self {
        let client = match agent {
            s if s.contains("Firefox/") || s.contains("FxiOS/") => Some("Firefox"),
            s if s.contains("Edg/") => Some("Edge"),
            s if s.contains("Chrome/") || s.contains("CriOS/") => Some("Chrome"),
            s if s.contains("Safari/") => Some("Safari"),
            s if s.contains("curl/") => Some("curl"),
            "" => None,
            _ => {
                return Self {
                    ip,
                    client: Some(Msg("server.trace.other").english()),
                    client_key: Some("server.trace.other".into()),
                    ..Default::default()
                };
            }
        };
        Self {
            ip,
            client: client.map(str::to_string),
            ..Default::default()
        }
    }
    pub async fn scope<T>(self, f: impl Future<Output = T>) -> T {
        REQUEST.scope(RefCell::new(self), f).await
    }
    pub fn current() -> Self {
        REQUEST.try_with(|v| v.borrow().clone()).unwrap_or_default()
    }
    fn edit(f: impl FnOnce(&mut Trace)) {
        let _ = REQUEST.try_with(|v| f(&mut v.borrow_mut()));
    }
    pub fn user(name: &str) {
        Self::edit(|v| v.login = crate::util::ident(name).ok().map(str::to_string));
    }
    pub fn reason(reason: &str) {
        Self::edit(|v| {
            v.reason_key = None;
            v.port_reason = None;
            v.reason = Some(reason.chars().take(240).collect())
        });
    }
    pub fn known_reason(message: Msg) {
        Self::edit(|v| {
            v.reason_key = Some(message.0.into());
            v.port_reason = None;
            v.reason = Some(message.english().chars().take(240).collect());
        });
    }
    pub fn known_method(message: Msg) {
        Self::edit(|v| {
            v.method_key = Some(message.0.into());
            v.method = Some(message.english());
        });
    }
    pub(crate) fn label_allowed(field: &str, key: &str) -> bool {
        key.len() <= 96
            && (key.starts_with("server.trace.") || field == "reason" && safe_failure(key))
    }

    fn generic_failure(action: &str) {
        let reason = match action {
            "deploy" | "preview" => Msg("server.trace.deploy"),
            "lifecycle" => Msg("server.trace.lifecycle"),
            "remove-instance" => Msg("server.trace.remove"),
            "service-restart" => Msg("server.trace.restart"),
            "detect" => Msg("server.trace.detect"),
            "domain-check" | "retry-https" => Msg("server.trace.domain"),
            "bind-domains" => Msg("server.trace.binding"),
            "proxy-apply" | "proxy-confirm" | "proxy-cancel" => Msg("server.trace.proxy"),
            "ports-apply" | "ports-confirm" | "ports-cancel" => Msg("server.trace.ports"),
            "route-save" | "route-delete" | "traefik-apply" => Msg("server.trace.route"),
            "traefik-dashboard-set" => Msg("server.trace.proxy"),
            "route-firewall" => Msg("server.trace.firewall"),
            "service-control" => Msg("server.trace.service"),
            "cleanup-run" => Msg("server.trace.cleanup"),
            _ => Msg("server.trace.rejected"),
        };
        Self::known_reason(reason);
    }
    pub fn add_labels(&self, meta: &mut serde_json::Value) {
        if let Some(text) = self.port_reason.as_ref().filter(|v| safe_port(v)) {
            meta["reason_presentation"] = serde_json::json!(text);
        }
        for (field, key) in [
            ("method", &self.method_key),
            ("client", &self.client_key),
            ("reason", &self.reason_key),
        ] {
            if let Some(key) = key
                && Self::label_allowed(field, key)
            {
                meta["labels"][field] = serde_json::json!(key);
            }
        }
    }
    // Never persist raw command output, request contents or deserialization errors.
    pub fn failure(action: &str, error: &anyhow::Error) {
        if let Some(text) = crate::problem::presentation(error) {
            if safe_failure(text.key) && text.args.as_object().is_some_and(|args| args.is_empty()) {
                return Self::known_reason(Msg(text.key));
            }
            if text.key == "server.detail.release" {
                return Self::known_reason(Msg("server.trace.restored"));
            }
            if safe_port(&text) {
                Self::edit(|trace| {
                    trace.reason = Some(text.render(crate::language::resolve("panel", "en")));
                    trace.reason_key = None;
                    trace.port_reason = Some(text);
                });
                return;
            }
            return Self::generic_failure(action);
        }
        // Only legacy failures without a message identity reach this point.
        let detail = error.to_string();
        let cause: &str = match detail.as_str() {
            msg if crate::broker::download::build_message(msg) => msg,
            "Перезапуск не разрешён для этого сервиса"
            | "Для этой службы перезапуск из панели запрещён"
            | "Сервис не найден"
            | "Управляйте службой на странице инстанса"
            | "На узле выполняется другое задание"
            | "Задание уже выполняется"
            | "Установите локальный исполнитель Arivo для этой операции"
            | "Нет связи с локальным исполнителем Arivo"
            | "Инстанс уже существует"
            | "Инстанс не найден"
            | "Нельзя удалить единственный инстанс"
            | "Подтвердите удаление выбранного инстанса"
            | "Выберите, что делать с данными инстанса"
            | "Инстанс изменился. Откройте удаление заново"
            | "Маршрут изменился. Обновите список и проверьте назначение домена"
            | "Удалить можно только остановленный дочерний инстанс"
            | "Локальный порт уже используется"
            | "Домен уже прикреплён к другому инстансу"
            | "Домен уже используется панелью"
            | "Домен не подключён на этом сервере"
            | "Адреса дублируются"
            | "Укажите до 128 доменов"
            | "Укажите полное доменное имя без схемы и порта"
            | "Настройте перенаправление во внешнем прокси"
            | "Маршрут выключен. Запустите инстанс"
            | "HTTPS обслуживает внешний прокси. Проверьте его настройки"
            | "Центр .test ещё не создан. Откройте локальный сайт и повторите проверку"
            | "Нет ответа HTTPS от прокси. Проверьте локальный сертификат и маршрут"
            | "Для доменов и маршрутов по пути выберите Caddy или Traefik в «Сеть → Прокси»"
            | "Подтвердите прямой доступ по IP без защиты прокси"
            | "Подтвердите или отмените изменение сети перед следующей операцией"
            | "Не удалось остановить Caddy. Прежние настройки восстановлены"
            | "Исходные сайты не прошли проверку. Переход отменён"
            | "Состояние сервера изменилось. Повторите проверку"
            | "Ошибка восстановления. Проверьте arivo-network-recover и журнал сервера"
            | "Для передачи TLS по SNI нужен Traefik"
            | "Веб-порты заняты сторонним прокси"
            | "Локальный сертификат Caddy ещё не готов. Повторите проверку"
            | "Нет ответа HTTPS от Caddy. Проверьте локальный сертификат и маршрут"
            | "Сертификат действует, но приложение вернуло ошибку. Проверьте порт и логи приложения"
            | "DNS не ответил вовремя. Проверьте записи A и AAAA"
            | "Не удалось найти домен в DNS. Проверьте записи A и AAAA"
            | "DNS указывает на частный адрес"
            | "Отсутствуют записи DNS"
            | "HTTPS недоступен. Проверьте сертификат и порт 443"
            | "Файл Compose изменился. Откройте предпросмотр заново"
            | "Не удалось собрать Docker-образ"
            | "Не прошла проверка итоговой конфигурации Compose"
            | "Образ недоступен. Проверьте адрес и тег"
            | "Сборка не завершена. Проверьте команду и зависимости"
            | "Приложение не прошло проверку HTTP"
            | "Служба не запустилась"
            | "Для развёртывания нужно 100 МиБ свободного места"
            | "Сбой нового релиза и восстановления прежней версии. Проверьте журнал"
            | "Приложение не прошло проверку HTTP. Предыдущий релиз восстановлен" => {
                &detail
            }
            _ if detail
                .strip_prefix("Порт ")
                .and_then(|s| s.split_once(' '))
                .is_some_and(|(port, rest)| {
                    port.parse::<u16>().is_ok()
                        && matches!(
                            rest,
                            "занят или недоступен. Выберите другой внешний порт"
                                | "занят или недоступен. Выберите другой порт"
                                | "уже занят. Измените порт приложения"
                                | "зарезервирован для Arivo"
                                | "принадлежит другой службе. Проверьте запуск"
                                | "закреплён за другим инстансом"
                                | "зарезервирован, выберите другой"
                                | "уже занят настройками одного из инстансов"
                        )
                }) =>
            {
                &detail
            }
            _ if detail.ends_with(". Предыдущий релиз восстановлен") => {
                "Новая версия не запустилась. Предыдущий релиз восстановлен"
            }
            _ => return Self::generic_failure(action),
        };
        Self::reason(cause);
    }
    pub fn method(name: &str) {
        Self::edit(|v| {
            v.method_key = None;
            v.method = Some(name.into())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn journal_accepts_only_reviewed_fixed_reasons_regardless_of_language()
    -> anyhow::Result<()> {
        for tag in ["en", "ru", "de"] {
            crate::language::resolve("panel", tag)
                .scope(Trace::default().scope(async {
                    for allowed in [
                        Msg("server.gateway.route_changed"),
                        Msg("server.ops.restart_blocked"),
                        Msg("server.ops.compose_validation"),
                    ] {
                        Trace::failure("route-delete", &anyhow::Error::new(allowed));
                        let trace = Trace::current();
                        assert_eq!(trace.reason.as_deref(), Some(allowed.english().as_str()));
                        let mut meta = serde_json::Value::Null;
                        trace.add_labels(&mut meta);
                        let mut rows = serde_json::json!([crate::store::with_event_text(
                            serde_json::json!({"reason":trace.reason}),
                            Some(meta.to_string()),
                        )]);
                        crate::store::present("events", &mut rows);
                        assert_eq!(rows[0]["display"]["reason"], allowed.to_string());
                    }
                    Trace::failure(
                        "route-delete",
                        &anyhow::Error::new(crate::language::Text {
                            key: "server.field.required",
                            args: serde_json::json!({"key":"internal-only"}),
                        }),
                    );
                    let redacted = Trace::current();
                    assert_eq!(redacted.reason_key.as_deref(), Some("server.trace.route"));
                    assert!(!serde_json::to_string(&redacted)?.contains("internal-only"));
                    Ok::<_, anyhow::Error>(())
                }))
                .await?;
        }
        Ok(())
    }

    #[tokio::test]
    async fn only_reviewed_port_numbers_are_stored_as_journal_arguments() {
        use crate::language::{Text, resolve};
        use serde_json::json;
        Trace::default()
            .scope(async {
                let error = crate::routes::check_port(22).unwrap_err();
                Trace::failure("deploy", &error);
                let record = Trace::current();
                let mut meta = serde_json::Value::Null;
                record.add_labels(&mut meta);
                assert_eq!(meta["reason_presentation"]["args"], json!({"port":"22"}));
                for tag in ["en", "ru", "de"] {
                    resolve("panel", tag)
                        .scope(async {
                            let mut view = json!([crate::store::with_event_text(
                                json!({"reason":record.reason}),
                                Some(meta.to_string())
                            )]);
                            crate::store::present("events", &mut view);
                            assert_eq!(view[0]["display"]["reason"], error.to_string());
                            assert!(error.to_string().contains("22"));
                            assert_eq!(view[0]["reason"], record.reason.as_deref().unwrap());
                        })
                        .await;
                }
                Trace::reason("manual");
                assert!(Trace::current().port_reason.is_none());
                for (key, args) in [
                    (
                        "server.checks.busy",
                        json!({"port":"8080","unexpected":"hidden"}),
                    ),
                    ("server.checks.busy", json!({"port":"hidden"})),
                    ("server.checks.owner", json!({"port":"65536"})),
                    (
                        "server.checks.used",
                        json!({"port":"8080","instance":"hidden"}),
                    ),
                    ("server.checks.used", json!({"port":"8080"})),
                ] {
                    Trace::failure("deploy", &anyhow::Error::new(Text { key, args }));
                    let trace = Trace::current();
                    let mut meta = serde_json::Value::Null;
                    trace.add_labels(&mut meta);
                    assert_eq!(trace.reason_key.as_deref(), Some("server.trace.deploy"));
                    assert!(meta.get("reason_presentation").is_none());
                    assert!(!meta.to_string().contains("hidden"));
                }
            })
            .await;
    }

    #[tokio::test]
    async fn concurrent_requests_keep_their_own_names_without_recording_unsafe_input() {
        let a = Trace::from_peer(Some("::1".parse().unwrap()), "Firefox/122 private text");
        let b = Trace::from_peer(Some("127.0.0.1".parse().unwrap()), "Chrome/123 Edg/123");
        let (one, two) = tokio::join!(
            a.scope(async {
                Trace::user("alex");
                tokio::task::yield_now().await;
                Trace::current()
            }),
            b.scope(async {
                Trace::user("invalid\ninput");
                Trace::failure("deploy", &anyhow::anyhow!("sensitive command text"));
                tokio::task::yield_now().await;
                Trace::current()
            })
        );
        assert_eq!(one.login.as_deref(), Some("alex"));
        assert_eq!(one.client.as_deref(), Some("Firefox"));
        assert_eq!(two.client.as_deref(), Some("Edge"));
        assert!(two.login.is_none());
        assert!(!two.reason.unwrap().contains("sensitive"));
        assert!(Trace::current().login.is_none());
    }
}
