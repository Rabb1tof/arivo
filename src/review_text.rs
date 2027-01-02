//! Display-only companions to the original, sanitized approval summary.
//! Keep the wire field names stable for earlier agents. No text here can
//! change an operation, its fingerprint or the data passed to an executor.
use crate::language::{Msg, Text};
use crate::runtime::deploy_review::labels::Line;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct ReviewText(BTreeMap<String, Value>);

impl ReviewText {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn set(&mut self, field: &str, text: impl Into<Text>) {
        self.0.insert(field.into(), json!(text.into()));
    }

    pub fn lines(&mut self, field: &str, messages: Vec<Text>) {
        if !messages.is_empty() {
            self.0.insert(field.into(), json!(messages));
        }
    }

    // Keep only the explanation of a redacted field that is actually included
    // in the receipt. Never copy a peer's private comparison or launch plan.
    pub fn deployment(&mut self, prefix: Line, field: &str, source: &str, metadata: &Value) {
        let Some(name) = Line::checked(field, &metadata["name"]) else {
            // An older node may have only the original, already redacted text.
            self.0.insert(
                format!("{} · {field}", prefix.source),
                json!({"deployment": {}}),
            );
            return;
        };
        let title = Line::join([prefix, name], " · ");
        let mut row = json!({});
        title.save(&mut row, "name");
        if let Some(value) = Line::checked(source, &metadata["value"]) {
            value.save(&mut row, "value");
        }
        self.0.insert(title.source, json!({"deployment":row}));
    }

    pub fn show(&self, source: &Value) -> Value {
        let mut result = json!({});
        let Some(fields) = source.as_object() else {
            return result;
        };
        for (field, raw) in fields {
            let mut item = Value::Null;
            if let Some(labels) = self.0.get(field).and_then(|item| item.get("deployment")) {
                let Some(title) = Line::checked(field, &labels["name"]) else {
                    let original = Text::original(field);
                    result[field] = json!({"name":original.to_string(),"labels":{"name":original}});
                    continue;
                };
                title.display(&mut item, "name");
                if let Some(value) = raw
                    .as_str()
                    .and_then(|v| Line::checked(v, &labels["value"]))
                {
                    value.display(&mut item, "value");
                }
                result[field] = item;
                continue;
            }
            if let Some(title) = heading(field) {
                item["name"] = json!(title.to_string());
                item["labels"]["name"] = json!(title);
            }
            // Only metadata for an existing, already public field may be
            // returned. Never treat a raw string or object as a translation.
            let value = self.0.get(field).and_then(Text::from_server).or_else(|| {
                raw.as_bool().map(|enabled| {
                    Msg(if enabled {
                        "server.review_field.yes"
                    } else {
                        "server.review_field.no"
                    })
                    .presentation()
                })
            });
            if let Some(text) = value {
                item["value"] = json!(text.to_string());
                item["labels"]["value"] = json!(text);
            }
            // A partial explanation is unsafe for a reviewed list. Leave
            // the complete source intact if a newer key is unavailable.
            if let Some(lines) = self.0.get(field).and_then(Value::as_array)
                && !lines.is_empty()
                && raw
                    .as_str()
                    .is_some_and(|s| s.split('\n').count() == lines.len())
                && let Some(messages) = lines
                    .iter()
                    .map(Text::from_server)
                    .collect::<Option<Vec<_>>>()
            {
                item["value"] = json!(
                    messages
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("\n")
                );
                item["lines"] = json!(messages);
            }
            if !item.is_null() {
                result[field] = item;
            }
        }
        result
    }
}

fn heading(field: &str) -> Option<Text> {
    if let Some(name) = field.strip_prefix("Настройки · ") {
        let caption = known(name).unwrap_or_else(|| Text::literal(name));
        return Some(Text {
            key: "server.review_field.settings",
            args: json!({"name":caption}),
        });
    }
    if let Some(name) = field.strip_prefix("Сборка · ") {
        return Some(Text {
            key: "server.review_field.build",
            args: json!({"name":name}),
        });
    }
    // The operation payload has one of three fixed subobjects. Preserve the
    // complete path as the map key even if two headings read the same.
    let key = field
        .split_once('.')
        .filter(|(p, _)| matches!(*p, "job" | "config" | "settings"))
        .map_or(field, |(_, k)| k);
    known(key)
}

fn known(key: &str) -> Option<Text> {
    Some(
        Msg(match key {
            "История" => "server.review_field.history",
            "Сбор" => "server.review_field.collection",
            "Полные IP" => "server.review_field.full_ip",
            "Учётные записи" => "server.review_field.accounts",
            "Распознавание клиентов" => "server.review_field.identify",
            "Тип сети" => "server.review_field.network",
            "Источники" => "server.review_field.sources",
            "Проекты через прокси" => "server.review_field.projects",
            "Домены через прокси" => "server.review_field.domains_proxy",
            "Хранение" => "server.review_field.retention",
            "Инстанс" | "instance" => "server.review_field.instance",
            "Хранилище" => "server.review_field.storage",
            "Простой" => "server.review_field.downtime",
            "Обновление" => "server.review_field.update",
            "Новое устройство" => "server.review_field.device",
            "Адрес" => "server.review_field.address",
            "Слушатель" => "server.review_field.listener",
            "Управление" => "server.review_field.control",
            "Обновление агента" => "server.review_field.agent_update",
            "Приглашение" => "server.review_field.invitation",
            "Последствия" => "server.review_field.effect",
            "Текущая версия" => "server.review_field.current",
            "Вернуть версию" => "server.review_field.rollback",
            "DNS · TCP и UDP 53" => "server.review_field.dns",
            "Разрешённые клиенты" => "server.review_field.clients",
            "Сервис" => "server.review_field.provider",
            "Подключение" => "server.review_field.connection",
            "Действие" | "action" => "server.review_field.action",
            "Получатель" => "server.review_field.recipient",
            "Переход на основной домен" => "server.review_field.redirect",
            "Публикация" => "server.review_field.exposure",
            "Начало окна" | "start" => "server.review_field.start",
            "Конец окна" | "end" => "server.review_field.end",
            "Пакеты" => "server.review_field.packages",
            "Наблюдатель" => "server.review_field.observer",
            "Операция Linux" => "server.review_field.linux",
            "Описание" => "server.review_field.description",
            "Пользователь Linux" => "server.review_field.user",
            "Отпечаток" => "server.review_field.fingerprint",
            "Срок до (UTC)" => "server.review_field.expires",
            "Резервная учётная запись" => "server.review_field.recovery",
            "Потребитель" => "server.review_field.consumer",
            "Зависимость" => "server.review_field.dependency",
            "Канал" | "channel" => "server.review_field.channel",
            "Тип выпуска" => "server.review_field.track",
            "Каталог только для чтения" => "server.review_field.readonly",
            "UUID раздела" => "server.review_field.uuid",
            "Будет удалено объектов" => "server.review_field.removing",
            "Область очистки" => "server.review_field.scope",
            "Оценка в байтах" => "server.review_field.estimate",
            "Первые 20 объектов" => "server.review_field.first",
            "Объекты" => "server.review_field.items",
            "Личный шаблон" => "server.review_field.personal",
            "Способ запуска" | "method" => "server.review_field.method",
            "Переменных без значений" => "server.review_field.empty",
            "Служба" | "service" => "server.review_field.service",
            "Изменение" => "server.review_field.change",
            "Порог памяти, МиБ" => "server.review_field.memory",
            "Процессор, %" => "server.review_field.cpu",
            "Лимит задач" => "server.review_field.tasks",
            "Порядок обновления" => "server.review_field.order",
            "Проверенная версия" => "server.review_field.verified",
            "План действует до" => "server.review_field.until",
            "Изменений в отчётах" => "server.review_field.diff",
            "Переход на основную версию" => "server.review_field.major",
            "Старая установка" => "server.review_field.legacy",
            "Каталог" => "server.review_field.catalog",
            "Серверы назначения" => "server.review_field.targets",
            "Сценарий" => "server.review_field.scenario",
            "Исходный сервер" => "server.review_field.source_node",
            "Источник при проверке" => "server.review_field.source_state",
            "Релиз назначения" => "server.review_field.target_release",
            "Параллельный запуск" => "server.review_field.parallel",
            "Коммит" => "server.review_field.commit",
            "Исходник" => "server.review_field.origin",
            "Назначение" => "server.review_field.destination",
            "Томов" => "server.review_field.volumes",
            "Переменных" | "variables" => "server.review_field.variables",
            "Данные и ключи" => "server.review_field.transfer",
            "Правило" => "server.review_field.rule",
            "Условие и действие" => "server.review_field.condition",
            "Состояние" => "server.review_field.state",
            "Профиль" => "server.review_field.profile",
            "Изменения" => "server.review_field.changes",
            "Сохранить на узле" => "server.review_field.save_on",
            "Сейчас" => "server.review_field.now",
            "Текущие сроки" => "server.review_field.old_periods",
            "После сохранения" => "server.review_field.after",
            "Новые сроки" => "server.review_field.new_periods",
            "Удаление" => "server.review_field.deletion",
            "Свободно на корневом разделе сервера (/), МиБ" => {
                "server.review_field.space"
            }
            "Этапы" => "server.review_field.steps",
            "Получатели" => "server.review_field.recipients",
            "project" => "server.review_field.project",
            "source" => "server.review_field.source",
            "update_id" => "server.review_field.update_id",
            "snapshot" => "server.review_field.snapshot",
            "component" => "server.review_field.component",
            "impact" => "server.review_field.impact",
            "release" => "server.review_field.release",
            "template" => "server.review_field.template",
            "branch" => "server.review_field.branch",
            "version" => "server.review_field.version",
            "port" => "server.review_field.port",
            "bind" => "server.review_field.bind",
            "publish" => "server.review_field.publish",
            "id" => "server.review_field.id",
            "enabled" => "server.review_field.enabled",
            "window_minutes" => "server.review_field.window_minutes",
            "generation" => "server.review_field.generation",
            "revision" => "server.review_field.revision",
            "intent" => "server.review_field.intent",
            "plan_id" => "server.review_field.plan_id",
            "server" => "server.review_field.server",
            "step" => "server.review_field.step",
            "delete_data" => "server.review_field.delete_data",
            "target" => "server.review_field.target",
            "domain" => "server.review_field.domain",
            "kind" => "server.review_field.kind",
            "endpoint" => "server.review_field.endpoint",
            "bucket" => "server.review_field.bucket",
            "namespace" => "server.review_field.namespace",
            "keep" => "server.review_field.keep",
            "cron" => "server.review_field.cron",
            "zone" | "message_timezone" => "server.review_field.zone",
            "host" => "server.review_field.host",
            "mode" => "server.review_field.mode",
            "engine" => "server.review_field.engine",
            "minutes" => "server.review_field.minutes",
            "ids" => "server.review_field.ids",
            "targets" => "server.review_field.nodes",
            "domains" => "server.review_field.domains",
            "ports" => "server.review_field.ports",
            "compose" => "server.review_field.compose",
            "git" => "server.review_field.git",
            "message_language" => "server.review_field.message_language",
            _ => return None,
        })
        .presentation(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_maintenance_window_never_drops_steps_or_presents_a_partial_translation() {
        // Eight nodes, each with a preflight, a package action, twelve
        // backups, twelve restore checks and twelve application actions.
        let count = 8 * (2 + 3 * 12);
        let mut labels = ReviewText::default();
        let mut titles = vec![Msg("server.care.check").presentation(); count];
        titles[count - 1] = Text {
            key: "absent",
            args: json!({}),
        };
        let source = json!({"Этапы":vec!["source";count].join("\n")});
        labels.lines("Этапы", titles.clone());
        assert!(labels.show(&source)["Этапы"].get("value").is_none());
        titles[count - 1] = Msg("server.care.no_commands").presentation();
        labels.lines("Этапы", titles);
        let view = labels.show(&source);
        assert_eq!(view["Этапы"]["lines"].as_array().unwrap().len(), count);
        assert!(
            view["Этапы"]["value"]
                .as_str()
                .unwrap()
                .ends_with("No commands have run yet.")
        );
        assert!(
            labels.show(&json!({"Этапы":"short"}))["Этапы"]
                .get("lines")
                .is_none()
        );
    }

    #[tokio::test]
    async fn captions_cannot_synthesize_fields_or_translate_a_user_value() {
        let mut labels = ReviewText::default();
        labels.set("redacted", Text::literal("not-visible"));
        labels.set("Простой", Msg("server.review_value.backup"));
        let receipt = json!({"name":"Включено","config.project":"Включено","job.enabled":true,
            "Настройки · Инстанс":"site:prod","Сборка · {name}":"v0 → v1","Простой":"source","custom":{"key":"server.review_value.on","args":{}}});
        let before = receipt.clone();
        for (tag, project, instance, yes) in [
            ("en", "Project", "Settings · Instance", "Yes"),
            ("ru", "Проект", "Настройки · Инстанс", "Да"),
            ("de", "Projekt", "Einstellungen · Instanz", "Ja"),
        ] {
            crate::language::resolve("panel", tag)
                .scope(async {
                    let view = labels.show(&receipt);
                    assert_eq!(view["config.project"]["name"], project);
                    assert_eq!(view["job.enabled"]["value"], yes);
                    assert_eq!(view["Настройки · Инстанс"]["name"], instance);
                    assert!(
                        view["Сборка · {name}"]["name"]
                            .as_str()
                            .unwrap()
                            .ends_with("{name}")
                    );
                    assert_eq!(
                        view["Простой"]["value"],
                        Msg("server.review_value.backup").to_string()
                    );
                    assert!(view["config.project"].get("value").is_none());
                    assert!(view.get("name").is_none() && view.get("custom").is_none());
                    assert!(!view.to_string().contains("not-visible"));
                    assert_eq!(receipt, before);
                })
                .await;
        }
    }
}
