//! Single registry for delegated HTTP, MCP and invited users. New operations
//! are denied until explicitly registered and granted to the caller.
use crate::util::field;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Serialize)]
pub struct Op {
    pub scope: &'static str,
    pub name: &'static str,
    pub zone: &'static str,
    pub right: &'static str,
    pub title: &'static str,
}
impl Op {
    const fn new(
        scope: &'static str,
        name: &'static str,
        zone: &'static str,
        right: &'static str,
        title: &'static str,
    ) -> Self {
        Self {
            scope,
            name,
            zone,
            right,
            title,
        }
    }
    pub fn id(&self) -> String {
        format!("{}.{}", self.scope, self.name)
    }
    pub fn per_server(&self) -> bool {
        self.scope == "node"
            || self.name.starts_with("personal-")
            || self.name.starts_with("probe-")
            || self.name.starts_with("migration-")
            || matches!(
                self.name,
                "diagnose" | "infrastructure" | "infrastructure-link"
            )
            || matches!(
                self.name,
                "profile-review"
                    | "profile-exceptions"
                    | "profile-apply"
                    | "trigger-list"
                    | "trigger-test"
                    | "trigger-save"
                    | "trigger-check"
                    | "trigger-pause"
                    | "trigger-delete"
                    | "care-options"
            )
            || matches!(
                self.name,
                "software"
                    | "scan-software"
                    | "scan-updates"
                    | "version-source"
                    | "version-reminder"
                    | "update-center"
            )
    }
    pub fn needs_human(&self) -> bool {
        matches!(
            self.name,
            "profile-apply"
                | "profile-exceptions"
                | "profile-delete"
                | "trigger-save"
                | "trigger-check"
                | "trigger-pause"
                | "trigger-delete"
                | "care-start"
                | "care-resume"
                | "care-stop"
                | "ports-apply"
                | "catalog-apply"
                | "personal-save"
                | "personal-delete"
                | "template-apply"
                | "client-user"
                | "client-issue"
                | "client-revoke"
                | "dependency-apply"
                | "backup-save"
                | "package-refresh"
                | "package-install"
                | "package-upgrade"
                | "package-cancel"
                | "server-reboot"
                | "app-update-start"
                | "app-update-resume"
                | "app-update-stop"
                | "probe-save"
                | "infrastructure-link"
                | "ssh-apply"
                | "linux-account-apply"
                | "linux-account-delete"
                | "probe-delete"
                | "backup-discard"
                | "access-log-save"
                | "access-log-clear"
                | "job-delete"
                | "ports-confirm"
                | "proxy-apply"
                | "proxy-confirm"
                | "route-firewall"
                | "remove-instance"
                | "cleanup-run"
                | "rollback-panel"
                | "release-track"
                | "start-release"
                | "retry-release"
                | "system-update"
                | "channel-set"
                | "service-config"
                | "unit-apply"
                | "disk-mount"
                | "invite"
                | "revoke"
                | "disable-fleet"
                | "migration-start"
                | "placement-start"
                | "bind-domains"
                | "placement-stop"
                | "dependency-branch"
        ) || (self.name.starts_with("access") && self.right != "read")
    }
    pub fn applicable(&self, whole_node: bool) -> bool {
        whole_node
            || matches!(
                self.name,
                "nodes"
                    | "projects"
                    | "templates"
                    | "code-profiles"
                    | "installed-recipe"
                    | "dependencies"
                    | "dependency-attach"
                    | "dependency-requests"
                    | "dependency-plan"
                    | "dependency-apply"
                    | "template-plan"
                    | "client-list"
                    | "client-plan"
                    | "client-user"
                    | "client-issue"
                    | "client-revoke"
                    | "template-apply"
                    | "backup-status"
                    | "backup-create"
                    | "backup-verify"
                    | "backup-discard"
                    | "history"
                    | "lifecycle"
                    | "verify-instance"
                    | "project-version"
                    | "deploy"
                    | "preview"
                    | "events"
                    | "timeline"
                    | "diagnose"
                    | "infrastructure"
                    | "deployment-tasks"
                    | "log-export"
                    | "service-log-export"
                    | "service-log-read"
                    | "access-log"
                    | "remove-instance"
            )
    }
}
pub static OPS: &[Op] = &[
    Op::new(
        "panel",
        "profile-list",
        "profiles",
        "read",
        "Профили подготовки серверов",
    ),
    Op::new(
        "panel",
        "profile-save",
        "profiles",
        "change",
        "Сохранить профиль без секретов",
    ),
    Op::new(
        "panel",
        "profile-delete",
        "profiles",
        "delete",
        "Удалить профиль и локальные исключения",
    ),
    Op::new(
        "panel",
        "profile-review",
        "profiles",
        "read",
        "Сравнить профиль с выбранным сервером",
    ),
    Op::new(
        "panel",
        "profile-exceptions",
        "profiles",
        "change",
        "Изменить локальные исключения профиля",
    ),
    Op::new(
        "panel",
        "profile-apply",
        "profiles",
        "change",
        "Применить выбранные настройки профиля",
    ),
    Op::new(
        "panel",
        "trigger-list",
        "triggers",
        "read",
        "Правила по событиям и результаты",
    ),
    Op::new(
        "panel",
        "trigger-test",
        "triggers",
        "read",
        "Проверить условие без запуска действия",
    ),
    Op::new(
        "panel",
        "trigger-save",
        "triggers",
        "change",
        "Сохранить правило по событию",
    ),
    Op::new(
        "panel",
        "trigger-check",
        "triggers",
        "change",
        "Проверить правило с учётом срока и паузы",
    ),
    Op::new(
        "panel",
        "trigger-pause",
        "triggers",
        "change",
        "Приостановить или возобновить правило",
    ),
    Op::new(
        "panel",
        "trigger-delete",
        "triggers",
        "delete",
        "Удалить правило по событию",
    ),
    Op::new(
        "panel",
        "care-options",
        "maintenance",
        "read",
        "Доступные этапы обслуживания сервера",
    ),
    Op::new(
        "panel",
        "care-plan",
        "maintenance",
        "read",
        "Подготовить план обслуживания без изменений",
    ),
    Op::new(
        "panel",
        "care-start",
        "maintenance",
        "change",
        "Запустить подтверждённый план обслуживания",
    ),
    Op::new(
        "panel",
        "care-status",
        "maintenance",
        "read",
        "Проверить состояние плана обслуживания",
    ),
    Op::new(
        "panel",
        "care-resume",
        "maintenance",
        "change",
        "Продолжить проверенный план с безопасного шага",
    ),
    Op::new(
        "panel",
        "care-stop",
        "maintenance",
        "change",
        "Остановить план после текущего действия",
    ),
    Op::new(
        "node",
        "linux-accounts",
        "linux-accounts",
        "read",
        "Пользователи, группы и сеансы Linux",
    ),
    Op::new(
        "node",
        "linux-account-plan",
        "linux-accounts",
        "read",
        "Проверить изменение локальной записи Linux",
    ),
    Op::new(
        "node",
        "linux-account-apply",
        "linux-accounts",
        "change",
        "Создать или изменить пользователя, группу или членство в Linux",
    ),
    Op::new(
        "node",
        "linux-account-delete",
        "linux-accounts",
        "delete",
        "Удалить пользователя или пустую группу Linux без файлов",
    ),
    Op::new(
        "node",
        "ssh-users",
        "ssh",
        "read",
        "Пользователи Linux и открытые сеансы",
    ),
    Op::new(
        "node",
        "ssh-access",
        "ssh",
        "read",
        "Отпечатки публичных ключей, сеансы и история SSH",
    ),
    Op::new(
        "node",
        "ssh-plan",
        "ssh",
        "read",
        "Проверить срок временного SSH-доступа и запасной способ входа",
    ),
    Op::new(
        "node",
        "ssh-apply",
        "ssh",
        "change",
        "Выдать или отозвать временный доступ SSH",
    ),
    Op::new(
        "panel",
        "infrastructure",
        "infrastructure",
        "read",
        "Карта доступных сервисов и последствия остановки",
    ),
    Op::new(
        "panel",
        "infrastructure-link",
        "infrastructure",
        "change",
        "Добавить или убрать ручную связь компонентов",
    ),
    Op::new(
        "node",
        "client-list",
        "clients",
        "read",
        "Клиенты сервиса и приглашения без секретов",
    ),
    Op::new(
        "node",
        "client-plan",
        "clients",
        "read",
        "Проверить действие с клиентом установленного сервиса",
    ),
    Op::new(
        "node",
        "client-user",
        "clients",
        "change",
        "Создать пользователя Headscale",
    ),
    Op::new(
        "node",
        "client-issue",
        "clients",
        "change",
        "Запросить выдачу ключа или приглашения владельцу",
    ),
    Op::new(
        "node",
        "client-revoke",
        "clients",
        "delete",
        "Отозвать ключ, приглашение или отключить узел",
    ),
    Op::new(
        "node",
        "disk-overview",
        "disks",
        "read",
        "Последний замер разделов, томов, приложений и журналов",
    ),
    Op::new(
        "node",
        "disk-history",
        "disks",
        "read",
        "История размера по ключу из замера",
    ),
    Op::new(
        "node",
        "disk-scan",
        "disks",
        "change",
        "Снять показания дисков и измерить рост данных",
    ),
    Op::new(
        "node",
        "disk-devices",
        "disks",
        "read",
        "SMART и подготовленные точки подключения",
    ),
    Op::new(
        "node",
        "disk-mount-plan",
        "mounts",
        "read",
        "Проверить подготовленное подключение только для чтения",
    ),
    Op::new(
        "node",
        "disk-mount",
        "mounts",
        "change",
        "Подключить подготовленное хранилище только для чтения",
    ),
    Op::new(
        "node",
        "unit-info",
        "services",
        "read",
        "Состояние, автозапуск, порты и таймеры systemd",
    ),
    Op::new(
        "node",
        "unit-plan",
        "systemd",
        "read",
        "Предпросмотр автозапуска и системных лимитов службы",
    ),
    Op::new(
        "node",
        "unit-apply",
        "systemd",
        "change",
        "Изменить автозапуск или лимиты разрешённой службы",
    ),
    Op::new(
        "panel",
        "probe-options",
        "availability",
        "read",
        "Опубликованные адреса инстансов",
    ),
    Op::new(
        "panel",
        "probe-list",
        "availability",
        "read",
        "Последние проверки, задержки и инциденты",
    ),
    Op::new(
        "panel",
        "probe-save",
        "availability",
        "change",
        "Наблюдать за адресом с другого подключённого узла",
    ),
    Op::new(
        "panel",
        "probe-run",
        "availability",
        "change",
        "Выполнить зарегистрированную проверку сейчас",
    ),
    Op::new(
        "panel",
        "probe-pause",
        "availability",
        "change",
        "Остановить или возобновить наблюдение",
    ),
    Op::new(
        "panel",
        "probe-delete",
        "availability",
        "delete",
        "Удалить проверку и её историю",
    ),
    Op::new(
        "panel",
        "diagnose",
        "diagnostics",
        "read",
        "Проверить состояние приложения, маршрута и ресурсов без внесения изменений",
    ),
    Op::new(
        "node",
        "timeline",
        "logs",
        "read",
        "История изменений, источники и промежутки без измерений",
    ),
    Op::new(
        "node",
        "advisories",
        "advisories",
        "read",
        "Сведения об исправлениях и сроках поддержки",
    ),
    Op::new(
        "node",
        "advisory-check",
        "advisories",
        "change",
        "Сопоставить компоненты с сообщениями поставщика и отчётами сборок",
    ),
    Op::new(
        "node",
        "advisory-defer",
        "advisories",
        "change",
        "Отложить предупреждение с причиной или вернуть его в список",
    ),
    Op::new(
        "node",
        "dependencies",
        "dependencies",
        "read",
        "Зависимости текущей сборки и отчёты CI",
    ),
    Op::new(
        "node",
        "dependency-attach",
        "dependencies",
        "change",
        "Прикрепить отчёт к конкретному коммиту или образу",
    ),
    Op::new(
        "node",
        "dependency-plan",
        "dependencies",
        "read",
        "Сравнить установленную сборку с готовым коммитом или образом",
    ),
    Op::new(
        "node",
        "dependency-apply",
        "dependencies",
        "install",
        "Обновить приложение из проверенной сборки с подтверждением владельца",
    ),
    Op::new(
        "node",
        "dependency-branch-plan",
        "dependencies",
        "read",
        "Проверить исходный коммит и сравнить точные изменения зависимостей Git",
    ),
    Op::new(
        "node",
        "dependency-branch",
        "git-write",
        "change",
        "Создать ветку обновления зависимостей с отдельным токеном владельца",
    ),
    Op::new(
        "node",
        "dependency-requests",
        "dependencies",
        "change",
        "Найти открытые PR и MR через уже подключённый Git",
    ),
    Op::new(
        "panel",
        "app-update-options",
        "app-updates",
        "read",
        "Получить инстансы для последовательного обновления",
    ),
    Op::new(
        "panel",
        "app-update-status",
        "app-updates",
        "read",
        "Этапы, результаты и остановка очереди",
    ),
    Op::new(
        "panel",
        "app-update-plan",
        "app-updates",
        "read",
        "Проверить выбранные версии и копии по порядку",
    ),
    Op::new(
        "panel",
        "app-update-start",
        "app-updates",
        "install",
        "Начать последовательное обновление группы",
    ),
    Op::new(
        "panel",
        "app-update-resume",
        "app-updates",
        "install",
        "Продолжить с первого незавершённого шага",
    ),
    Op::new(
        "panel",
        "app-update-stop",
        "app-updates",
        "change",
        "Приостановить или отменить очередь обновлений",
    ),
    Op::new(
        "node",
        "package-requirements",
        "components",
        "read",
        "Проверить компоненты сервера для выбранного способа развёртывания",
    ),
    Op::new(
        "node",
        "package-list",
        "components",
        "read",
        "Доступные компоненты и обновления пакетного менеджера",
    ),
    Op::new(
        "node",
        "package-refresh",
        "os-updates",
        "change",
        "Обновить метаданные доверенных источников ОС",
    ),
    Op::new(
        "node",
        "package-install-plan",
        "package-install",
        "read",
        "Рассчитать установку разрешённого компонента",
    ),
    Op::new(
        "node",
        "package-install",
        "package-install",
        "install",
        "Установить выбранный компонент и проверить версию",
    ),
    Op::new(
        "node",
        "package-upgrade-plan",
        "os-updates",
        "read",
        "Проверить зависимости, перезапуски и окно обновления",
    ),
    Op::new(
        "node",
        "package-upgrade",
        "os-updates",
        "change",
        "Выполнить согласованный план обновления ОС",
    ),
    Op::new(
        "node",
        "package-cancel",
        "os-updates",
        "change",
        "Отменить ожидающее обновление пакетов",
    ),
    Op::new(
        "node",
        "system-boot",
        "servers",
        "read",
        "Текущее ядро и возврат после перезагрузки",
    ),
    Op::new(
        "node",
        "server-reboot",
        "reboot",
        "change",
        "Перезагрузить выбранный сервер с отдельным подтверждением",
    ),
    Op::new(
        "node",
        "template-plan",
        "updates",
        "read",
        "Сравнить установленный шаблон, настройки и образы с каталогом",
    ),
    Op::new(
        "node",
        "template-apply",
        "updates",
        "install",
        "Применить подтверждённое обновление шаблона и проверить инстанс",
    ),
    Op::new(
        "node",
        "backup-status",
        "backups",
        "read",
        "Резервные копии приложений и даты проверки восстановления",
    ),
    Op::new(
        "node",
        "backup-save",
        "backup-storage",
        "change",
        "Подключить зашифрованное хранилище",
    ),
    Op::new(
        "node",
        "backup-refresh",
        "backup-storage",
        "change",
        "Обновить список копий из хранилища",
    ),
    Op::new(
        "node",
        "backup-create",
        "backups",
        "change",
        "Остановить запись, создать копию и возобновить работу",
    ),
    Op::new(
        "node",
        "backup-verify",
        "backups",
        "change",
        "Восстановить для проверки без публикации портов, оставить по выбору",
    ),
    Op::new(
        "node",
        "backup-discard",
        "backups",
        "delete",
        "Удалить изолированный тестовый инстанс",
    ),
    Op::new(
        "node",
        "catalog-status",
        "applications",
        "read",
        "Действующий и доступный каталоги",
    ),
    Op::new(
        "node",
        "installed-recipe",
        "applications",
        "read",
        "Применённая редакция шаблона",
    ),
    Op::new(
        "node",
        "catalog-check",
        "updates",
        "change",
        "Проверить подпись, совместимость и изменения каталога",
    ),
    Op::new(
        "node",
        "catalog-apply",
        "updates",
        "install",
        "Принять проверенную редакцию каталога",
    ),
    Op::new(
        "node",
        "access-log",
        "requests",
        "read",
        "История входящих обращений со скрытыми IP",
    ),
    Op::new(
        "node",
        "access-log-full",
        "addresses",
        "read",
        "Полные адреса входящих обращений",
    ),
    Op::new(
        "node",
        "access-log-settings",
        "requests",
        "read",
        "Параметры сбора и хранения обращений",
    ),
    Op::new(
        "node",
        "access-log-save",
        "requests",
        "change",
        "Настроить сбор обращений",
    ),
    Op::new(
        "node",
        "access-log-clear",
        "requests",
        "delete",
        "Очистить историю обращений",
    ),
    Op::new(
        "panel",
        "software",
        "servers",
        "read",
        "Инвентаризация установленного ПО",
    ),
    Op::new(
        "panel",
        "scan-software",
        "servers",
        "change",
        "Обновить снимок программ",
    ),
    Op::new(
        "panel",
        "scan-updates",
        "updates",
        "change",
        "Проверить доступные версии",
    ),
    Op::new(
        "panel",
        "update-center",
        "updates",
        "read",
        "Сводка обновлений",
    ),
    Op::new(
        "panel",
        "version-source",
        "updates",
        "change",
        "Назначить источник версии",
    ),
    Op::new(
        "panel",
        "version-reminder",
        "updates",
        "change",
        "Отложить или пропустить версию",
    ),
    Op::new(
        "panel",
        "jobs",
        "automation",
        "read",
        "Расписания и результаты заданий",
    ),
    Op::new(
        "panel",
        "job-preview",
        "automation",
        "read",
        "Ближайшие запуски расписания",
    ),
    Op::new(
        "panel",
        "job-save",
        "automation",
        "change",
        "Сохранить задание",
    ),
    Op::new(
        "panel",
        "job-pause",
        "automation",
        "change",
        "Приостановить или продолжить задание",
    ),
    Op::new(
        "panel",
        "job-delete",
        "automation",
        "delete",
        "Удалить задание",
    ),
    Op::new(
        "panel",
        "job-run",
        "automation",
        "change",
        "Запустить задание сейчас",
    ),
    Op::new(
        "panel",
        "nodes",
        "servers",
        "read",
        "Список разрешённых серверов",
    ),
    Op::new("panel", "settings", "panel", "read", "Настройки интерфейса"),
    Op::new(
        "panel",
        "save-settings",
        "panel",
        "change",
        "Сохранить настройки интерфейса",
    ),
    Op::new(
        "panel",
        "access-check",
        "network",
        "read",
        "Проверить адрес панели",
    ),
    Op::new("panel", "access", "network", "read", "Адреса панели"),
    Op::new(
        "panel",
        "access-stage",
        "network",
        "change",
        "Подготовить переход на другой адрес",
    ),
    Op::new(
        "panel",
        "access-lan",
        "network",
        "change",
        "Настроить локальный вход",
    ),
    Op::new(
        "panel",
        "access-confirm",
        "network",
        "change",
        "Подтвердить адрес после проверки",
    ),
    Op::new(
        "panel",
        "access-mode",
        "network",
        "change",
        "Изменить способ входа по сети",
    ),
    Op::new(
        "panel",
        "access-domain",
        "network",
        "change",
        "Изменить домены панели",
    ),
    Op::new(
        "panel",
        "access-ip",
        "network",
        "change",
        "Настроить вход по IP",
    ),
    Op::new(
        "panel",
        "channels",
        "integrations",
        "read",
        "Получатели уведомлений",
    ),
    Op::new(
        "panel",
        "channel-set",
        "integrations",
        "change",
        "Изменить получателя уведомлений",
    ),
    Op::new(
        "panel",
        "rules-set",
        "integrations",
        "change",
        "Сохранить правила уведомлений",
    ),
    Op::new(
        "panel",
        "test-channel",
        "integrations",
        "change",
        "Проверить канал доставки",
    ),
    Op::new(
        "panel",
        "deliveries",
        "logs",
        "read",
        "История доставки уведомлений",
    ),
    Op::new(
        "panel",
        "retry-delivery",
        "integrations",
        "change",
        "Повторить доставку",
    ),
    Op::new(
        "panel",
        "migration-review",
        "migration",
        "read",
        "Проверить перенос инстанса с томами и ключами приложения",
    ),
    Op::new(
        "panel",
        "migration-start",
        "migration",
        "install",
        "Передать данные и запустить проверенную копию",
    ),
    Op::new(
        "panel",
        "migration-status",
        "migration",
        "read",
        "Состояние и результат переноса с данными",
    ),
    Op::new(
        "panel",
        "placement-review",
        "applications",
        "install",
        "Проверить групповое размещение",
    ),
    Op::new(
        "panel",
        "placement-start",
        "applications",
        "install",
        "Начать подтверждённое размещение",
    ),
    Op::new(
        "panel",
        "placement-stop",
        "applications",
        "change",
        "Остановить исходный инстанс",
    ),
    Op::new(
        "panel",
        "placements",
        "applications",
        "read",
        "История размещений",
    ),
    Op::new(
        "panel",
        "rollback-panel",
        "updates",
        "change",
        "Вернуть предыдущую версию панели",
    ),
    Op::new(
        "panel",
        "release",
        "updates",
        "read",
        "Версии панели и агентов",
    ),
    Op::new(
        "panel",
        "check-release",
        "updates",
        "read",
        "Проверить наличие выпуска",
    ),
    Op::new(
        "panel",
        "release-track",
        "updates",
        "change",
        "Выбрать канал обновлений панели и агентов",
    ),
    Op::new(
        "panel",
        "start-release",
        "updates",
        "install",
        "Обновить панель и агентов",
    ),
    Op::new(
        "panel",
        "retry-release",
        "updates",
        "install",
        "Продолжить обновление",
    ),
    Op::new(
        "panel",
        "update-checks",
        "updates",
        "change",
        "Расписание проверки панели",
    ),
    Op::new(
        "panel",
        "domain-catalog",
        "network",
        "change",
        "Управление адресной книгой",
    ),
    Op::new("panel", "invite", "access", "install", "Пригласить сервер"),
    Op::new("panel", "revoke", "access", "delete", "Отключить сервер"),
    Op::new(
        "panel",
        "disable-fleet",
        "access",
        "delete",
        "Выключить приём агентов",
    ),
    Op::new("node", "overview", "servers", "read", "Состояние сервера"),
    Op::new(
        "node",
        "history",
        "servers",
        "read",
        "История метрик сервера или службы",
    ),
    Op::new("node", "traffic", "network", "read", "Сетевой трафик"),
    Op::new(
        "node",
        "usage",
        "servers",
        "read",
        "Использование ресурсов панелью",
    ),
    Op::new(
        "node",
        "storage",
        "servers",
        "read",
        "Настройки хранения метрик",
    ),
    Op::new(
        "node",
        "save-storage",
        "servers",
        "change",
        "Изменить хранение метрик",
    ),
    Op::new(
        "node",
        "services",
        "services",
        "read",
        "Службы и контейнеры",
    ),
    Op::new(
        "node",
        "docker-logs",
        "services",
        "read",
        "Проверить драйвер и ротацию логов контейнера",
    ),
    Op::new(
        "node",
        "service-config",
        "services",
        "change",
        "Задать права управления службой",
    ),
    Op::new(
        "node",
        "service-restart",
        "services",
        "change",
        "Перезапустить разрешённую службу",
    ),
    Op::new(
        "node",
        "service-control",
        "services",
        "change",
        "Действие с выбранной службой",
    ),
    Op::new("node", "security", "access", "read", "События безопасности"),
    Op::new(
        "node",
        "security-summary",
        "access",
        "read",
        "Сводка входов",
    ),
    Op::new(
        "node",
        "cleanup-policy",
        "servers",
        "read",
        "Правила очистки",
    ),
    Op::new(
        "node",
        "cleanup-preview",
        "servers",
        "read",
        "Предпросмотр очистки",
    ),
    Op::new(
        "node",
        "save-cleanup",
        "servers",
        "change",
        "Сохранить правила очистки",
    ),
    Op::new(
        "node",
        "cleanup-run",
        "servers",
        "delete",
        "Выполнить подтверждённую очистку",
    ),
    Op::new(
        "node",
        "update-status",
        "updates",
        "read",
        "Версия сервера и состояние обновления",
    ),
    Op::new(
        "node",
        "system-update",
        "updates",
        "install",
        "Применить обновление агента",
    ),
    Op::new("node", "domains", "network", "read", "Домены и сертификаты"),
    Op::new(
        "node",
        "route-firewall",
        "network",
        "change",
        "Открыть маршрут в UFW",
    ),
    Op::new(
        "node",
        "retry-https",
        "network",
        "change",
        "Повторить выпуск сертификата",
    ),
    Op::new(
        "node",
        "domain-check",
        "network",
        "read",
        "Диагностика домена",
    ),
    Op::new(
        "node",
        "dns-options",
        "network",
        "read",
        "Проверить частные адреса, TCP и UDP 53 для AdGuard Home",
    ),
    Op::new(
        "node",
        "ports",
        "network",
        "read",
        "Слушающие порты и правила UFW",
    ),
    Op::new(
        "node",
        "ports-preview",
        "network",
        "read",
        "Проверить изменения правил UFW",
    ),
    Op::new(
        "node",
        "ports-apply",
        "network",
        "change",
        "Применить правила с автоматическим откатом",
    ),
    Op::new(
        "node",
        "ports-confirm",
        "network",
        "change",
        "Подтвердить сетевые изменения",
    ),
    Op::new(
        "node",
        "ports-cancel",
        "network",
        "change",
        "Отменить сетевые изменения",
    ),
    Op::new(
        "node",
        "proxy",
        "network",
        "read",
        "Состояние прокси и маршруты",
    ),
    Op::new(
        "node",
        "proxy-ca",
        "network",
        "read",
        "Сертификат центра локального прокси",
    ),
    Op::new(
        "node",
        "proxy-preview",
        "network",
        "read",
        "Проверить переход на другой прокси",
    ),
    Op::new(
        "node",
        "proxy-apply",
        "network",
        "change",
        "Сменить прокси с откатом",
    ),
    Op::new(
        "node",
        "proxy-confirm",
        "network",
        "change",
        "Подтвердить смену прокси",
    ),
    Op::new(
        "node",
        "proxy-cancel",
        "network",
        "change",
        "Отменить смену прокси",
    ),
    Op::new(
        "node",
        "route-save",
        "network",
        "change",
        "Сохранить маршрут",
    ),
    Op::new(
        "node",
        "route-delete",
        "network",
        "delete",
        "Удалить маршрут",
    ),
    Op::new(
        "node",
        "route-check",
        "network",
        "read",
        "Проверить маршрут",
    ),
    Op::new("node", "events", "logs", "read", "Журнал событий"),
    Op::new(
        "node",
        "log-export",
        "logs",
        "read",
        "Выгрузить разрешённый журнал",
    ),
    Op::new(
        "node",
        "service-log-read",
        "logs",
        "read",
        "Читать журнал службы без выгрузки",
    ),
    Op::new(
        "node",
        "service-log-export",
        "logs",
        "read",
        "Выгрузить журнал службы",
    ),
    Op::new(
        "node",
        "projects",
        "applications",
        "read",
        "Инстансы проектов",
    ),
    Op::new(
        "node",
        "templates",
        "applications",
        "read",
        "Каталог шаблонов",
    ),
    Op::new(
        "node",
        "personal-preview",
        "personal",
        "read",
        "Показать переносимые настройки инстанса без секретов",
    ),
    Op::new(
        "panel",
        "personal-save",
        "personal",
        "change",
        "Сохранить проверенный личный шаблон",
    ),
    Op::new(
        "panel",
        "personal-templates",
        "personal",
        "read",
        "Список личных шаблонов",
    ),
    Op::new(
        "panel",
        "personal-template",
        "personal",
        "read",
        "Открыть настройки для независимой установки",
    ),
    Op::new(
        "panel",
        "personal-delete",
        "personal",
        "delete",
        "Удалить личный шаблон без изменения инстансов",
    ),
    Op::new(
        "node",
        "code-profiles",
        "applications",
        "read",
        "Пресеты запуска ботов, обработчиков и сайтов из Git",
    ),
    Op::new(
        "node",
        "deployment-tasks",
        "applications",
        "read",
        "Ход операций над инстансами",
    ),
    Op::new(
        "node",
        "deploy",
        "applications",
        "install",
        "Развернуть или обновить инстанс",
    ),
    Op::new(
        "node",
        "preview",
        "applications",
        "install",
        "Проверить настройки перед установкой",
    ),
    Op::new(
        "node",
        "detect",
        "applications",
        "install",
        "Проверить файлы Git и получить настройки запуска без исполнения кода",
    ),
    Op::new(
        "node",
        "source-files",
        "applications",
        "install",
        "Выбрать файл на сервере",
    ),
    Op::new(
        "node",
        "source-access",
        "integrations",
        "read",
        "Посмотреть разрешённые подключения или проверить источник",
    ),
    Op::new(
        "node",
        "port-status",
        "network",
        "read",
        "Проверить доступность порта",
    ),
    Op::new(
        "node",
        "lifecycle",
        "applications",
        "change",
        "Запустить, остановить, перезапустить или откатить инстанс",
    ),
    Op::new(
        "node",
        "remove-instance",
        "applications",
        "delete",
        "Удалить инстанс с выбором судьбы данных",
    ),
    Op::new(
        "node",
        "bind-domains",
        "network",
        "change",
        "Изменить адреса приложения",
    ),
    Op::new(
        "node",
        "verify-instance",
        "applications",
        "read",
        "Проверить работу инстанса",
    ),
    Op::new(
        "node",
        "project-version",
        "applications",
        "read",
        "Проверить версии компонентов инстанса",
    ),
    Op::new(
        "node",
        "git-rule",
        "applications",
        "read",
        "Правило автодеплоя",
    ),
    Op::new(
        "node",
        "save-rule",
        "applications",
        "change",
        "Настроить автодеплой",
    ),
];
pub fn lookup(scope: &str, name: &str) -> Option<&'static Op> {
    OPS.iter().find(|op| op.scope == scope && op.name == name)
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Deny,
    Ask,
    Allow,
}

#[derive(Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Target {
    pub node: String,
    pub project: String,
    pub instance: String,
}
impl Target {
    pub fn allows(&self, node: &str, resource: &str) -> bool {
        if self.node != node {
            return false;
        }
        if self.project.is_empty() {
            return true;
        }
        let Some((project, instance)) = resource.split_once(':') else {
            return false;
        };
        self.project == project
            && !instance.is_empty()
            && (self.instance.is_empty() || self.instance == instance)
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Rule {
    pub operation: String,
    pub node: String,
    pub resource: String,
    pub mode: Mode,
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Policy {
    pub targets: Vec<Target>,
    pub zones: Vec<String>,
    pub rights: Vec<String>,
    pub mode: Mode,
    pub rules: Vec<Rule>,
    pub templates: Vec<String>,
    pub packages: Vec<String>,
    pub full_spec: bool,
    // Snapshot when issuing a key. The server always rebuilds it on input.
    pub operations: Vec<String>,
}

impl Policy {
    pub fn prepare(&mut self, nodes: &Value) -> Result<()> {
        ensure!(
            !self.targets.is_empty() && self.targets.len() <= 128,
            "Выберите хотя бы один сервер"
        );
        let known = nodes.as_array().context("Не удалось получить серверы")?;
        for t in &self.targets {
            ensure!(
                known.iter().any(|r| r["id"] == t.node),
                "Неизвестный сервер"
            );
            ensure!(
                (t.project.is_empty() && t.instance.is_empty())
                    || (crate::deploy::slug(&t.project)
                        && (t.instance.is_empty() || crate::deploy::slug(&t.instance))),
                "Укажите проект и при необходимости инстанс"
            );
        }
        ensure!(
            !self.zones.is_empty()
                && self.zones.len() <= OPS.len()
                && self
                    .zones
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    == self.zones.len()
                && self.zones.iter().all(|z| OPS.iter().any(|op| op.zone == z)),
            "Выберите доступные зоны"
        );
        ensure!(
            !self.rights.is_empty()
                && self.rights.len() <= 4
                && self
                    .rights
                    .iter()
                    .all(|s| matches!(s.as_str(), "read" | "change" | "install" | "delete")),
            "Выберите операции"
        );
        ensure!(
            self.templates.len() <= 64
                && self
                    .templates
                    .iter()
                    .all(|id| id == "3x-ui" || crate::deploy::slug(id)),
            "Проверьте идентификатор шаблона"
        );
        ensure!(
            self.packages.len() <= crate::packages::COMPONENTS.len()
                && self
                    .packages
                    .iter()
                    .all(|p| crate::packages::COMPONENTS.contains(&p.as_str())),
            "Выберите разрешённые системные компоненты"
        );
        self.operations = OPS
            .iter()
            .filter(|op| {
                self.zones.iter().any(|v| v == op.zone) && self.rights.iter().any(|v| v == op.right)
            })
            .map(Op::id)
            .collect();
        ensure!(
            !self.operations.is_empty(),
            "В выбранных зонах нет таких операций"
        );
        ensure!(self.rules.len() <= 128, "Слишком много исключений");
        for (i, r) in self.rules.iter().enumerate() {
            ensure!(
                r.mode != Mode::Ask
                    || !matches!(
                        r.operation.as_str(),
                        "node.client-list" | "node.client-plan"
                    ),
                "Для чтения списка и плана клиентов выберите «Разрешить» или «Запретить». Выдачу и отзыв подтверждает владелец"
            );
            ensure!(
                self.operations.contains(&r.operation)
                    && self.targets.iter().any(|t| t.node == r.node),
                "Правило за пределами выбранного доступа"
            );
            ensure!(
                r.resource.is_empty() || self.permits(&r.node, &r.resource),
                "Укажите разрешённый инстанс"
            );
            ensure!(
                !self.rules[..i].iter().any(|other| other.node == r.node
                    && other.operation == r.operation
                    && other.resource == r.resource),
                "Проверьте повторяющиеся правила"
            );
        }
        Ok(())
    }
    pub fn permits(&self, node: &str, resource: &str) -> bool {
        self.targets.iter().any(|t| t.allows(node, resource))
    }
    pub fn includes(&self, node: &str) -> bool {
        self.targets.iter().any(|t| t.node == node)
    }
    pub fn mode_for(&self, op: &Op, node: &str, resource: &str) -> Mode {
        // A plan can be copied from a second grant. The assignment authorizing
        // the change must independently allow reviewing the same server.
        if op.name == "access-log-full"
            && !lookup("node", "access-log")
                .is_some_and(|read| self.mode_for(read, node, resource) == Mode::Allow)
        {
            return Mode::Deny;
        }
        if op.name == "ssh-apply"
            && !lookup("node", "ssh-plan")
                .is_some_and(|read| self.mode_for(read, node, "") == Mode::Allow)
        {
            return Mode::Deny;
        }
        if !self.includes(node)
            || !self.operations.contains(&op.id())
            || !op.applicable(self.permits(node, ""))
        {
            return Mode::Deny;
        }
        if op.zone == "clients"
            && op.right != "read"
            && !["client-list", "client-plan"].into_iter().all(|name| {
                lookup("node", name)
                    .is_some_and(|read| self.mode_for(read, node, resource) == Mode::Allow)
            })
        {
            return Mode::Deny;
        }
        if matches!(op.name, "linux-account-apply" | "linux-account-delete")
            && !lookup("node", "linux-account-plan")
                .is_some_and(|read| self.mode_for(read, node, "") == Mode::Allow)
        {
            return Mode::Deny;
        }
        let applicable = |r: &&Rule| {
            r.operation == op.id()
                && r.node == node
                && (r.resource.is_empty() || r.resource == resource)
        };
        let mode = self
            .rules
            .iter()
            .filter(applicable)
            .max_by_key(|r| !r.resource.is_empty())
            .map(|r| r.mode)
            .unwrap_or(if op.right == "read" {
                Mode::Allow
            } else {
                self.mode
            });
        if mode == Mode::Ask && matches!(op.name, "client-list" | "client-plan") {
            // Legacy approval-only reads never conferred direct access.
            Mode::Deny
        } else if mode == Mode::Allow && op.needs_human() {
            Mode::Ask
        } else {
            mode
        }
    }
    // Only the member UI needs the local client switch. A project and its
    // client list must both be readable for at least one common target.
    // Keep each permission's own rules and targets when checking groups.
    pub(crate) fn shows_clients(&self, node: &str, readers: &[&Policy]) -> bool {
        let (Some(list), Some(projects)) =
            (lookup("node", "client-list"), lookup("node", "projects"))
        else {
            return false;
        };
        if !self.operations.contains(&list.id())
            || (!self.templates.is_empty()
                && !self
                    .templates
                    .iter()
                    .any(|id| matches!(id.as_str(), "outline" | "headscale")))
        {
            return false;
        }
        let broad = self.mode_for(list, node, "") == Mode::Allow;
        readers.iter().any(|reader| {
            if reader.mode_for(projects, node, "") != Mode::Allow {
                return false;
            }
            let both = |id: &str| {
                self.permits(node, id)
                    && reader.permits(node, id)
                    && self.mode_for(list, node, id) == Mode::Allow
                    && reader.mode_for(projects, node, id) == Mode::Allow
            };
            if !broad {
                return self.rules.iter().any(|rule| {
                    rule.operation == "node.client-list"
                        && rule.node == node
                        && !rule.resource.is_empty()
                        && both(&rule.resource)
                });
            }
            self.targets.iter().filter(|t| t.node == node).any(|t| {
                if !t.instance.is_empty() {
                    return both(&format!("{}:{}", t.project, t.instance));
                }
                reader.targets.iter().filter(|r| r.node == node).any(|r| {
                    if !r.instance.is_empty() {
                        both(&format!("{}:{}", r.project, r.instance))
                    } else {
                        t.project.is_empty() || r.project.is_empty() || t.project == r.project
                    }
                })
            })
        })
    }

    // A compact snapshot has IDs, but no project-to-replica mapping. Do
    // not infer membership from a container name when a project is excluded.
    pub(crate) fn metric_visible(&self, node: &str, id: &str) -> bool {
        self.permits(node, "")
            && lookup("node", "services").is_some_and(|op| {
                self.mode_for(op, node, id) == Mode::Allow
                    && !self.rules.iter().any(|r| {
                        r.node == node
                            && r.operation == "node.services"
                            && r.mode != Mode::Allow
                            && !r.resource.is_empty()
                            && crate::broker::unit(&r.resource).is_err()
                    })
            })
    }
    pub(crate) fn filter_metrics(&self, node: &str, snapshot: &mut Value) {
        if let Some(obj) = snapshot.as_object_mut() {
            obj.remove("discovery");
        }
        if let Some(services) = snapshot.get_mut("services").and_then(Value::as_object_mut) {
            services.retain(|id, _| self.metric_visible(node, id));
        }
    }

    pub fn visible(&self, nodes: &Value) -> Value {
        Value::Array(nodes.as_array().into_iter().flatten().filter(|entry|self.includes(field(entry,"id"))).map(|entry|{
            let mut item=json!({"id":entry["id"],"name":entry["name"],"online":entry["online"],"local":entry["local"],"version":entry["version"],"control":entry["control"],"updates":entry["updates"]});
            if lookup("node","overview").is_some_and(|op|self.mode_for(op,field(entry,"id"),"")==Mode::Allow){
                item["snapshot"]=entry["snapshot"].clone();
                self.filter_metrics(field(entry,"id"),&mut item["snapshot"]);
            }
            item
        }).collect())
    }
    pub fn check(&self, op: &Op, node: &str, resource: &str, data: &Value) -> Result<Mode> {
        let mode = self.mode_for(op, node, resource);
        ensure!(
            mode != Mode::Deny && (resource.is_empty() || self.permits(node, resource)),
            "Нет прав на выбранное действие или объект"
        );
        if matches!(op.name, "package-install" | "package-install-plan") {
            ensure!(
                self.packages.iter().any(|pkg| data["component"] == *pkg),
                "Компонент не разрешён для этого ключа"
            );
        }
        if !self.templates.is_empty() && matches!(op.name, "deploy" | "preview") {
            let template = field(&data["config"], "template");
            ensure!(
                data.get("update_id").is_none() && self.templates.iter().any(|s| s == template),
                "Разрешены только выбранные шаблоны"
            );
        }
        match op.name {
            "lifecycle" => ensure!(
                matches!(
                    field(data, "action"),
                    "start" | "stop" | "restart" | "rollback" | "reconcile"
                ),
                "Удаление доступно отдельной операцией"
            ),
            "source-access" => ensure!(
                matches!(
                    field(data, "action"),
                    "list" | "image" | "repositories" | "refs"
                ),
                "Новые секреты вводятся владельцем в панели"
            ),
            "service-control" if field(data, "action") == "update" => ensure!(
                self.rights.iter().any(|s| s == "install"),
                "Для обновления нужно право установки"
            ),
            "deploy" | "preview" if !self.permits(node, "") => {
                ensure!(
                    data["config"].get("connections").is_none(),
                    "Сохранённое подключение требует доступа к серверу"
                );
                if let Some(cfg) = data.get("config") {
                    ensure!(
                        cfg.get("source")
                            .and_then(Value::as_str)
                            .is_none_or(|src| src.is_empty())
                            || !field(cfg, "template").is_empty()
                            || !field(cfg, "repo").is_empty()
                            || cfg["method"] == "docker"
                            || !field(cfg, "compose_yaml").is_empty(),
                        "Файлы на сервере требуют полного доступа к выбранной VPS"
                    );
                }
            }
            _ => {}
        }
        if op.name == "save-cleanup" && data["policy"]["mode"] == "auto" {
            return Ok(Mode::Ask);
        }
        Ok(mode)
    }
}
pub fn resource(op: &Op, data: &Value) -> Result<String> {
    Ok(match op.name {
        "personal-preview" | "personal-save" | "diagnose" => crate::util::text(data, "id")?.into(),
        "timeline" => field(data, "target").into(),
        "service-control" | "service-restart" | "service-config" | "docker-logs" => {
            field(data, "id").into()
        }
        "backup-status" => field(data, "id").into(),
        "deploy" if data.get("update_id").is_some() => crate::util::text(data, "update_id")?.into(),
        "deploy" | "preview" => {
            let cfg = &data["config"];
            let project = crate::util::text(cfg, "project")?;
            let instance = crate::util::text(cfg, "instance")?;
            if !crate::deploy::slug(project) || !crate::deploy::slug(instance) {
                bail!("Проверьте проект и инстанс")
            }
            format!("{project}:{instance}")
        }
        "dependencies"
        | "dependency-attach"
        | "dependency-requests"
        | "client-list"
        | "client-plan"
        | "client-user"
        | "client-issue"
        | "client-revoke"
        | "dependency-plan"
        | "dependency-apply"
        | "dependency-branch-plan"
        | "dependency-branch"
        | "template-plan"
        | "template-apply"
        | "backup-create"
        | "backup-verify"
        | "backup-discard"
        | "installed-recipe"
        | "lifecycle"
        | "verify-instance"
        | "remove-instance"
        | "project-version"
        | "bind-domains" => crate::util::text(data, "id")?.into(),
        _ => String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hidden_containers_are_not_exposed_in_the_node_summary() -> Result<()> {
        let nodes = json!([{"id":"local","snapshot":{"services":{"docker:db":{"cpu":0},"docker:front":{"cpu":1}}}}]);
        let policy: Policy = serde_json::from_value(json!({"targets":[{"node":"local"}],
            "operations":["node.overview","node.services"],"rights":["read"],
            "rules":[{"operation":"node.services","node":"local","resource":"docker:db","mode":"deny"}]}))?;
        let visible = policy.visible(&nodes);
        assert!(
            visible[0]["snapshot"]["services"]
                .get("docker:db")
                .is_none()
        );
        assert_eq!(visible[0]["snapshot"]["services"]["docker:front"]["cpu"], 1);
        Ok(())
    }

    #[test]
    fn client_hint_needs_overlapping_project_and_client_read_targets() -> Result<()> {
        let nodes = json!([{"id":"local","snapshot":{"privileges":{"enabled":["clients"]}}}]);
        let make = |name: &str, project: &str, instance: &str| -> Result<Policy> {
            Ok(serde_json::from_value(json!({
                "targets":[{"node":"local","project":project,"instance":instance}],
                "operations":[name], "rights":["read"]
            }))?)
        };
        let projects = make("node.projects", "office", "prod")?;
        let mut clients = make("node.client-list", "office", "prod")?;
        assert!(clients.shows_clients("local", &[&projects, &clients]));
        assert!(clients.shows_clients("local", &[&clients, &projects]));
        assert!(!clients.shows_clients("local", &[&clients]));
        assert!(!clients.shows_clients("edge", &[&projects, &clients]));
        assert!(!clients.shows_clients("local", &[&make("node.projects", "office", "dev")?]));
        clients.templates.push("wg-easy".into());
        assert!(!clients.shows_clients("local", &[&projects]));
        clients.templates.push("outline".into());
        assert!(clients.shows_clients("local", &[&projects]));
        clients.targets[0].instance.clear();
        let broad = make("node.projects", "office", "")?;
        assert!(clients.shows_clients("local", &[&projects]));
        assert!(clients.shows_clients("local", &[&broad]));
        assert!(!clients.shows_clients("local", &[&make("node.projects", "other", "")?]));
        clients.rules.push(Rule {
            node: "local".into(),
            operation: "node.client-list".into(),
            mode: Mode::Deny,
            ..Default::default()
        });
        assert!(!clients.shows_clients("local", &[&projects]));
        clients.rules.push(Rule {
            node: "local".into(),
            operation: "node.client-list".into(),
            mode: Mode::Allow,
            resource: "office:prod".into(),
        });
        assert!(clients.shows_clients("local", &[&projects]));
        assert!(!clients.shows_clients("local", &[&make("node.projects", "office", "dev")?]));
        assert!(clients.visible(&nodes)[0].get("clients_enabled").is_none());
        assert!(clients.visible(&nodes)[0].get("snapshot").is_none());
        Ok(())
    }

    #[test]
    fn docker_log_limits_are_not_granted_by_an_old_services_snapshot() -> Result<()> {
        let nodes = serde_json::json!([{"id":"local"}]);
        let mut grant: Policy = serde_json::from_value(serde_json::json!({
            "targets":[{"node":"local"}],"rights":["read"],"zones":["services"],
            "operations":["node.services"],"mode":"allow"
        }))?;
        let op = lookup("node", "docker-logs").unwrap();
        assert!(grant.mode_for(op, "local", "") == Mode::Deny);
        grant.prepare(&nodes)?;
        assert!(grant.mode_for(op, "local", "") == Mode::Allow);
        assert!(!op.applicable(false));
        Ok(())
    }

    #[test]
    fn client_read_rules_deny_legacy_ask_and_reject_new_ask() -> Result<()> {
        let nodes = serde_json::json!([{"id":"local"}]);
        let mut grant: Policy = serde_json::from_value(serde_json::json!({
            "targets":[{"node":"local"}],"rights":["read"],"zones":["clients"],"mode":"allow"
        }))?;
        grant.prepare(&nodes)?;
        for name in ["client-list", "client-plan"] {
            let op = lookup("node", name).unwrap();
            grant.rules = vec![Rule {
                node: "local".into(),
                operation: op.id(),
                mode: Mode::Ask,
                ..Default::default()
            }];
            assert_eq!(grant.mode_for(op, "local", ""), Mode::Deny);
            assert!(grant.prepare(&nodes).is_err());
            for mode in [Mode::Allow, Mode::Deny] {
                grant.rules[0].mode = mode;
                grant.prepare(&nodes)?;
                assert_eq!(grant.mode_for(op, "local", ""), mode);
            }
        }
        Ok(())
    }
    #[test]
    fn registry_is_unique_and_all_operations_opt_in() {
        let mut ids = std::collections::BTreeSet::new();
        for op in OPS {
            assert!(ids.insert(op.id()), "{}", op.id());
            assert!(matches!(op.scope, "panel" | "node"));
            assert!(matches!(op.right, "read" | "change" | "install" | "delete"));
            assert!(!op.title.is_empty());
            assert_eq!(Policy::default().mode_for(op, "local", ""), Mode::Deny);
        }
        assert!(lookup("panel", "api-keys").is_none());
        assert!(lookup("node", "transfer-source").is_none());
        assert!(lookup("node", "transfer-data").is_none());
    }
    #[test]
    fn template_and_service_scope_cannot_be_bypassed_by_an_alternative_payload() -> Result<()> {
        let mut policy: Policy = serde_json::from_value(json!({
            "targets":[{"node":"local","project":"shop"}],
            "zones":["applications","network"],"rights":["read","install","change"],
            "mode":"allow","templates":["uptime-kuma"],
            "rules":[{"operation":"node.lifecycle","node":"local","resource":"shop:prod","mode":"ask"}]
        }))?;
        policy.prepare(&json!([{"id":"local"}]))?;
        let life = lookup("node", "lifecycle").unwrap();
        assert_eq!(policy.mode_for(life, "local", "shop:prod"), Mode::Ask);
        assert_eq!(policy.mode_for(life, "local", "shop:dev"), Mode::Allow);
        assert!(
            policy
                .check(life, "local", "shop:prod", &json!({"action":"remove"}))
                .is_err()
        );
        assert!(
            policy
                .check(life, "other", "shop:prod", &json!({"action":"restart"}))
                .is_err()
        );
        assert!(
            policy
                .check(life, "local", "other:prod", &json!({"action":"restart"}))
                .is_err()
        );
        let deploy = lookup("node", "deploy").unwrap();
        let data = json!({"config":{"template":"uptime-kuma","project":"shop","instance":"test"}});
        assert!(policy.check(deploy, "local", "shop:test", &data).is_ok());
        let mut conflict = data;
        conflict["update_id"] = json!("shop:other");
        assert!(
            policy
                .check(deploy, "local", "shop:other", &conflict)
                .is_err()
        );
        assert_eq!(
            policy.mode_for(lookup("node", "ports-apply").unwrap(), "local", ""),
            Mode::Deny
        );
        policy.targets[0].project.clear();
        assert_eq!(
            policy.mode_for(lookup("node", "ports-apply").unwrap(), "local", ""),
            Mode::Ask
        );
        Ok(())
    }
}
