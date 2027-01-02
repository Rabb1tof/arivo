<p align="center">
  <img src="./web/panel.svg" width="72" height="72" alt="">
</p>

<h1 align="center">Arivo</h1>

<!-- arivo-languages -->
[English](README.md) · **Русский**
<!-- source-sha256: 433471f01647f34cc5709d29dfe09bd48d5e61c44546209431757e9ed56ca862 translation-sha256: cdbc5e0792968ddefe8abb4f1491b6e9570856497d4deb97430081978743a887 -->
<!-- /arivo-languages -->

<p align="center">Управление Linux-серверами, приложениями и доступом из одной панели.</p>
<p align="center">
  <a href="https://github.com/Rabb1tof/arivo/releases/latest"><img alt="Стабильный выпуск" src="https://img.shields.io/github/v/release/Rabb1tof/arivo?label=stable&amp;color=147d64"></a>
  <a href="https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.2"><img alt="Тестовая версия 0.20.0-rc.2" src="https://img.shields.io/badge/preview-0.20.0--rc.2-e47634"></a>
  <a href="https://github.com/Rabb1tof/arivo/actions/workflows/ci.yml?query=branch%3Amain"><img alt="Проверки ветки main" src="https://github.com/Rabb1tof/arivo/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="./LICENSE"><img alt="Лицензия MIT" src="https://img.shields.io/badge/license-MIT-465775"></a>
</p>
<p align="center">
  <a href="#установка">Установка</a> ·
  <a href="./docs/README.ru.md">Документация</a> ·
  <a href="./docs/templates.ru.md">Каталог</a> ·
  <a href="./CHANGELOG.ru.md">Что нового</a> ·
  <a href="./docs/roadmap.ru.md">План разработки</a>
</p>

![Обзор сервера. Выбор машины, графики нагрузки и запущенные проекты](docs/overview.png)

*Пример русскоязычной панели из прежней версии. В 0.20.0-rc.2 [английский, русский или немецкий язык](docs/languages.ru.md) можно выбрать отдельно для своей учётной записи и каждого получателя уведомлений.*

Arivo работает на вашем сервере. Панель показывает нагрузку и состояние служб, разворачивает приложения из Git, готовых образов и локальных файлов, управляет обновлениями и резервными копиями. К одной панели можно подключить несколько серверов.

> [!NOTE]
> **Предрелиз 0.20.0-rc.2** снижает нагрузку при наблюдении за SSH, помогает восстановить загрузку страниц и уточняет сообщения об обновлениях. Можно выбирать [теги образов для каждого инстанса](docs/templates.ru.md#теги-образов), проверять связанные сервисы вместе и управлять [маршрутами Traefik](docs/proxy.ru.md#маршруты-traefik-на-сервере) всего сервера. Для входа в Dashboard используется сеанс панели. Перед обновлением сохраните копии конфигурации, базы и данных приложений. [Порядок обновления и ограничения отката](docs/release-channels.ru.md#переход-на-0200-rc2).

## Установка

Нужны Linux с systemd и cgroup v2, x86_64 или ARM64, доступ через sudo, curl, OpenSSL 3 и gzip. [Подробные требования, выбор прокси и разрешений](docs/installation.ru.md).

**Последняя стабильная версия**

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh
```

**Предрелиз 0.20.0-rc.2** · для тестового сервера после [публикации выпуска](https://github.com/Rabb1tof/arivo/releases/tag/v0.20.0-rc.2)

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/download/v0.20.0-rc.2/install.sh | sh
```

Обе команды запускают скрипт из GitHub. Чтобы проверить файл до исполнения, используйте команду с закреплённой контрольной суммой из [описания выпуска](https://github.com/Rabb1tof/arivo/releases).

<details>
<summary>Установка в Docker, агент и предварительный просмотр удаления</summary>

Запустить стабильную панель в контейнере

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- --docker
```

Для второго сервера сначала создайте приглашение в разделе **Серверы**. В стабильном канале можно установить агент этой командой. Для предрелиза используйте точную версию из приглашения.

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/install.sh | sh -s -- agent
```

Проверить, что затронет удаление стабильной установки

```sh
curl -fsSL https://github.com/Rabb1tof/arivo/releases/latest/download/uninstall.sh | sh -s -- --dry-run
```

[Подключение агента](docs/servers.ru.md) · [Сохранение приложений и удаление](docs/operations.ru.md#удаление)

</details>

## Первый вход

1. Откройте адрес из терминала. Если выбран локальный режим, выполните показанную команду SSH на своём компьютере и оставьте окно открытым.
2. Введите одноразовый код владельца в течение 10 минут. Получить новый до регистрации можно командой `sudo arivo setup-code`.
3. Настройте способ входа. На тестовой версии выберите сервер вверху меню и откройте **Серверы**. При установке только для наблюдения локальный администратор может изменить разрешения через `sudo arivo settings`.

## Что хотите сделать?

| Задача | С чего начать |
| --- | --- |
| Запустить готовое приложение | [Проекты → Шаблоны](docs/templates.ru.md) |
| Развернуть приватный репозиторий | [Общее подключение Git или ключ одного проекта](docs/deploy.ru.md#приватные-репозитории-и-образы) |
| Установить приложение без Git | [Образ, файл Compose или программа Linux](docs/deploy.ru.md#развёртывание-без-git) |
| Проверить работающий проект Compose | [Контейнеры и журналы](docs/services-storage.ru.md#разобрать-внешний-compose) · [Привязка без перезапуска](docs/operations.ru.md#связать-внешний-compose) |
| Дать доступ коллеге | [Участники Arivo и пользователи Linux](docs/accounts.ru.md) · [SSH](docs/ssh.ru.md) |
| Подключить свой SSH-ключ | [Пользователи Linux → Добавить SSH-ключ](docs/ssh.ru.md#выдать-ключ) · [Веб-терминал](docs/ssh.ru.md#терминал) |
| Освободить место на диске | [Очистка журналов и файлов](docs/services-storage.ru.md#выборочная-очистка) · [Логи Docker и Compose](docs/deploy.ru.md#ротация-логов-docker-и-compose) |
| Понять, кто обращается к домену | [Журнал → Обращения](docs/maintenance.ru.md#журнал-обращений) |
| Подключить домен или открыть порт | [HTTPS](docs/domains.ru.md) · [Прокси](docs/proxy.ru.md) · [TCP, UDP и UFW](docs/ports.ru.md) |
| Обновить систему или панель | [Пакеты и приложения](docs/system-updates.ru.md) · [Панель и агенты](docs/release-channels.ru.md) |
| Защитить данные | [Резервные копии и проверка восстановления](docs/backups.ru.md) |
| Подключить автоматизацию | [API, MCP и подтверждения](docs/automation.ru.md) · [Задания](docs/maintenance.ru.md) |

[Все руководства](docs/README.ru.md) · [Разработка и тесты](docs/development.ru.md) · [Сообщить о проблеме](https://github.com/Rabb1tof/arivo/issues/new/choose) · [MIT](LICENSE)
