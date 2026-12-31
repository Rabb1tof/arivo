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
            v.reason = Some(reason.chars().take(240).collect())
        });
    }
    pub fn known_reason(message: Msg) {
        Self::edit(|v| {
            v.reason_key = Some(message.0.into());
            v.reason = Some(message.english().chars().take(240).collect());
        });
    }
    pub fn known_method(message: Msg) {
        Self::edit(|v| {
            v.method_key = Some(message.0.into());
            v.method = Some(message.english());
        });
    }
    pub fn add_labels(&self, meta: &mut serde_json::Value) {
        for (field, key) in [
            ("method", &self.method_key),
            ("client", &self.client_key),
            ("reason", &self.reason_key),
        ] {
            if let Some(key) = key
                && key.starts_with("server.trace.")
                && key.len() <= 96
            {
                meta["labels"][field] = serde_json::json!(key);
            }
        }
    }
    // Never persist raw command output, request contents or deserialization errors.
    pub fn failure(action: &str, error: &anyhow::Error) {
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
            _ => match action {
                "deploy" | "preview" => {
                    "Не удалось подготовить или запустить релиз. Проверьте настройки и журнал сервера"
                }
                "lifecycle" => "Инстанс не перешёл в запрошенное состояние. Проверьте его журнал",
                "remove-instance" => {
                    "Не удалось удалить инстанс. Проверьте принадлежность данных и журнал исполнителя"
                }
                "service-restart" => "Служба не подтвердила перезапуск. Проверьте журнал сервера",
                "detect" => {
                    "Не удалось прочитать файлы проекта. Проверьте адрес Git, ветку и каталог"
                }
                "domain-check" | "retry-https" => "Проверьте DNS, сертификат и доступ к порту 443",
                "bind-domains" => "Проверьте адреса и доступность портов приложения",
                "proxy-apply" | "proxy-confirm" | "proxy-cancel" => {
                    "Не удалось изменить режим прокси. Проверьте статус перехода в разделе «Сеть → Прокси»"
                }
                "ports-apply" | "ports-confirm" | "ports-cancel" => {
                    "Не удалось изменить правила UFW. Проверьте состояние в разделе «Сеть → Порты»"
                }
                "route-save" | "route-delete" => {
                    "Проверьте доступ к сервису, его порт и уникальность имени маршрута"
                }
                "route-firewall" => "Проверьте маршруты и действующие правила UFW на сервере",
                "service-control" => "Проверьте разрешение на управление и журнал сервиса",
                "cleanup-run" => "Очистка не подтверждена. Проверьте актуальный список файлов",
                _ => "Запрос отклонён. Проверьте параметры операции и журнал сервера",
            },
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
