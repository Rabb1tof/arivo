# План предрелизов Arivo

<!-- arivo-languages -->
[English](roadmap.md) · **Русский**
<!-- source-sha256: 7f35265c8e6a5d2cb0657651fbb7f76e05c54ca40ccbf7e148b1603cdc44dbac translation-sha256: b59531fb5acd972bd06bb96a97339518a582b6307e30bade6571278cf0d94be4 -->
<!-- /arivo-languages -->

Версия ведёт к этапу в GitHub, номер задачи — к описанию сценария и критериям проверки. Состояние этапа смотрите по открытым задачам. Закрытая задача означает, что реализация проверена и вошла в общую ветку. Доступные для установки сборки перечислены в [выпусках](https://github.com/Rabb1tof/arivo/releases).

Все публикуемые сборки этого цикла — предрелизы. Этапы 0.15.0 и 0.16.0 объединены через отдельные PR без установочных выпусков. Их функции входят в накопительную 0.17.0. [Порядок установки и выбор канала](release-channels.ru.md).

## 0.20.0-rc.3 · Защита SSH и доступ к Dashboard

[Порядок перехода и откат](release-channels.ru.md#переход-на-0200-rc3)

- Проверять [доступ SSH](ssh.ru.md) и исправлять расхождение портов в Fail2ban. Согласовать смену порта SSH с защитой и вернуть прежние настройки по таймеру.
- Открывать [Traefik Dashboard](proxy.ru.md#просмотр-traefik-dashboard) на отдельной странице. Выбирать [часовой пояс сообщений](operations.ru.md#доставка-уведомлений) для каждого получателя. Сохранять язык интерфейса между вкладками и входами в панель.
- Обновлять состояние служб без полного обхода systemd и Docker при каждом кратковременном запуске.

## 0.20.0-rc.2 · Наблюдение за SSH, восстановление страниц и уведомления

[Порядок перехода и откат](release-channels.ru.md#переход-на-0200-rc2)

- Проверять [события SSH](ssh.ru.md) без регулярного перебора всех имён служб в журнале. Возобновлять прерванную загрузку страницы с сохранением выбранного сервера.
- Открывать [быстрые действия](operations.ru.md#обновление-панели-и-ключи) из обзора, выбирать [язык интерфейса](languages.ru.md) в боковой панели и получать [подробные сообщения об обновлениях](operations.ru.md#доставка-уведомлений) для каждого канала.

## 0.20.0-rc.1 · Обновления приложений и маршруты сервера

[Порядок перехода и откат](release-channels.ru.md#переход-на-0200-rc1)

- [#198](https://github.com/Rabb1tof/arivo/issues/198) — выбрать [тег образа](templates.ru.md#теги-образов) для одного инстанса и подтвердить замену связанных образов.
- [#190](https://github.com/Rabb1tof/arivo/issues/190) — управлять [маршрутами Traefik](proxy.ru.md#маршруты-traefik-на-сервере), выбрать лендинг для 3x-ui и открыть Dashboard через панель.

## 0.19.0-rc.1 · Работа с сервером, SSH и языки

[Порядок перехода и откат](review-0.19-rc1.ru.md) · [Проверки #182–187, SSH и #189](acceptance-182-187.ru.md) · [Проверки локализации #188](acceptance-188.ru.md)

- **#182–184** — Найти контейнер по порту или ID, проверить реплики Compose и проследить ошибку запроса по журналам и событиям.
- **#185–186** — Разобрать пик нагрузки на процессор, оценить автозапуск после перезагрузки, проверить Git, изменения при развёртывании, результаты восстановления копий и DNS.
- **#187** — Сверить локальные файлы с работающим проектом Compose и [привязать его без повторного развёртывания](operations.ru.md#связать-внешний-compose).
- **SSH** — [Проверить вход после изменений](ssh.ru.md), сверить порты Fail2ban и настроить оповещения для каждого сервера.
- **#188–189** — Выбрать [языки учётной записи и уведомлений](languages.ru.md) независимо друг от друга. Новая панель получает [базовые разрешения](server-permissions.ru.md). При обновлении сохраняется выбор администратора.

## 0.18.1-rc.2 · Исправления после повторного ревью

[Порядок перехода](review-0.18.1-rc2.ru.md) · [Изменения в панели и исполнителе](https://github.com/Rabb1tof/arivo/pull/180)

Исправлены подтверждения системных операций, ротация журнала Traefik, восстановление после переустановки, обработка снимков restic и перенос приложений. Обновлены плановые проверки и доставка уведомлений. Для завершения настройки dpkg введено отдельное локальное разрешение.

## 0.18.1-rc.1 · Исправления после ревью

[Порядок перехода](review-0.18.1.ru.md) · [Изменения в панели и исполнителе](https://github.com/Rabb1tof/arivo/pull/178)

Проверены восстановление копий, обновление контейнеров, расписания и журнал обращений. Исправлены [подключение агента](https://github.com/Rabb1tof/arivo/issues/172), [выборка последних входов](https://github.com/Rabb1tof/arivo/issues/173), [уведомления SSH](https://github.com/Rabb1tof/arivo/issues/174) и [обновление пакетов APT](https://github.com/Rabb1tof/arivo/issues/176).

## [0.18.0 · Серверы, доступ и SSH](https://github.com/Rabb1tof/arivo/milestone/18)

### 0.18.0-rc.2

Один накопительный предрелиз объединяет обращения пользователей, повторную проверку прав оператора и замечания ревью V01–V38. [Что изменится при обновлении и как проверить результат](review-0.18-rc2.ru.md).

| Область | Что проверить | Задачи |
| --- | --- | --- |
| Расписание и очистка | Ежедневный отчёт по Москве, разовая проверка, выбор источников, отдельное подтверждение автоматического удаления. Старое подтверждение утрачивает силу после сохранения. | [#140](https://github.com/Rabb1tof/arivo/issues/140) · [#141](https://github.com/Rabb1tof/arivo/issues/141) · [#137](https://github.com/Rabb1tof/arivo/issues/137) · [#154](https://github.com/Rabb1tof/arivo/issues/154) · [#157](https://github.com/Rabb1tof/arivo/issues/157) · [#160](https://github.com/Rabb1tof/arivo/issues/160) |
| Логи и обращения | Ротация Docker, просмотр служебных записей по запросу, фильтры, группы обращений и подробности User-Agent. | [#148](https://github.com/Rabb1tof/arivo/issues/148) · [#152](https://github.com/Rabb1tof/arivo/issues/152) · [#139](https://github.com/Rabb1tof/arivo/issues/139) · [#151](https://github.com/Rabb1tof/arivo/issues/151) |
| SSH и Linux | Выдача ключа из карточки, адрес подключения, диагностика, терминал, правила SSH и Fail2ban, повторное создание группы с новым GID. | [#142](https://github.com/Rabb1tof/arivo/issues/142) · [#143](https://github.com/Rabb1tof/arivo/issues/143) · [#144](https://github.com/Rabb1tof/arivo/issues/144) · [#145](https://github.com/Rabb1tof/arivo/issues/145) · [#147](https://github.com/Rabb1tof/arivo/issues/147) · [#131](https://github.com/Rabb1tof/arivo/issues/131) |
| События входа | История после паузы, одновременные входы, быстрая доставка и открытие колокольчика во время опроса. | [#146](https://github.com/Rabb1tof/arivo/issues/146) · [#130](https://github.com/Rabb1tof/arivo/issues/130) · [#168](https://github.com/Rabb1tof/arivo/issues/168) · [#167](https://github.com/Rabb1tof/arivo/issues/167) |
| Доступ и интерфейс | Проверка прав оператора и владельца, ключи API, выход из панели, закрытие окон и кнопки в строках портов. | [#115](https://github.com/Rabb1tof/arivo/issues/115) · [#165](https://github.com/Rabb1tof/arivo/issues/165) · [#169](https://github.com/Rabb1tof/arivo/issues/169) · [#170](https://github.com/Rabb1tof/arivo/issues/170) · [#149](https://github.com/Rabb1tof/arivo/issues/149) · [#150](https://github.com/Rabb1tof/arivo/issues/150) |
| Резервные копии | Последняя проверенная копия, сверка приложения, период простоя, свежий адрес после старта. Повтор проверки существующего снимка и завершение очистки restic. | [#120](https://github.com/Rabb1tof/arivo/issues/120) · [#121](https://github.com/Rabb1tof/arivo/issues/121) · [#127](https://github.com/Rabb1tof/arivo/issues/127) · [#132](https://github.com/Rabb1tof/arivo/issues/132) · [#155](https://github.com/Rabb1tof/arivo/issues/155) · [#158](https://github.com/Rabb1tof/arivo/issues/158) · [#166](https://github.com/Rabb1tof/arivo/issues/166) |
| Развёртывание | Закрепление ревизии Git, привязка образов, длинные имена Compose, адреса и пути при восстановлении. | [#162](https://github.com/Rabb1tof/arivo/issues/162) · [#122](https://github.com/Rabb1tof/arivo/issues/122) · [#124](https://github.com/Rabb1tof/arivo/issues/124) · [#125](https://github.com/Rabb1tof/arivo/issues/125) · [#135](https://github.com/Rabb1tof/arivo/issues/135) · [#156](https://github.com/Rabb1tof/arivo/issues/156) |
| Перенос | Состояние и образ фонового приложения, совместимость агентов и защита данных в процессе копирования. | [#123](https://github.com/Rabb1tof/arivo/issues/123) · [#136](https://github.com/Rabb1tof/arivo/issues/136) · [#159](https://github.com/Rabb1tof/arivo/issues/159) · [#164](https://github.com/Rabb1tof/arivo/issues/164) |
| Обновление и подтверждения | Проверка фактического результата после потери связи, защита аварийного комплекта и завершение обновления после запоздалого старта. | [#126](https://github.com/Rabb1tof/arivo/issues/126) · [#133](https://github.com/Rabb1tof/arivo/issues/133) · [#153](https://github.com/Rabb1tof/arivo/issues/153) · [#161](https://github.com/Rabb1tof/arivo/issues/161) |
| Мониторинг и оповещения | Порядок доставки, пропуски измерений, статусы Telegram, отзыв доступа и защита от повторной отправки после сбоя записи. | [#128](https://github.com/Rabb1tof/arivo/issues/128) · [#129](https://github.com/Rabb1tof/arivo/issues/129) · [#134](https://github.com/Rabb1tof/arivo/issues/134) · [#138](https://github.com/Rabb1tof/arivo/issues/138) · [#163](https://github.com/Rabb1tof/arivo/issues/163) |

### 0.18.0-rc.1

В первую сборку вошли управление серверами, работа с SSH и обновлённая документация. Устанавливать её отдельно перед rc.2 не требуется.

| Этап | Результат | Задачи |
| --- | --- | --- |
| 1. Серверы | Выбор сервера вверху меню, отдельный список и быстрые действия. Для одного сервера показатели отображаются один раз. | [#73](https://github.com/Rabb1tof/arivo/issues/73) · [#74](https://github.com/Rabb1tof/arivo/issues/74) |
| 2. Доступ | Создание пользователя и основной группы Linux, разделение прав команды Arivo и клиентов приложений. | [#75](https://github.com/Rabb1tof/arivo/issues/75) · [#76](https://github.com/Rabb1tof/arivo/issues/76) |
| 3. Понятные действия | Обновление из «О панели», подключение Git, уведомления, панорама на широких экранах, последствия отключения агентов и других важных операций. | [#97](https://github.com/Rabb1tof/arivo/issues/97) · [#77](https://github.com/Rabb1tof/arivo/issues/77) · [#78](https://github.com/Rabb1tof/arivo/issues/78) · [#88](https://github.com/Rabb1tof/arivo/issues/88) |
| 4. Подготовка SSH | Отдельное разрешение администратора, проверка правил, резервный вход и локальный откат без связи с панелью. | [#85](https://github.com/Rabb1tof/arivo/issues/85) · [#81](https://github.com/Rabb1tof/arivo/issues/81) |
| 5. Выдача доступа | Выбор учётной записи, генерация и загрузка ключей, срок и ограничения по адресу, пароль Linux и правила входа. | [#79](https://github.com/Rabb1tof/arivo/issues/79) · [#80](https://github.com/Rabb1tof/arivo/issues/80) · [#82](https://github.com/Rabb1tof/arivo/issues/82) |
| 6. Администрирование | Ограничения для пользователей и групп, защита root, порт SSH и управление подтверждёнными сеансами. | [#83](https://github.com/Rabb1tof/arivo/issues/83) · [#84](https://github.com/Rabb1tof/arivo/issues/84) |
| 7. Назначения | Публичные ключи в профиле, приглашения для получателей и отзыв доступа на нескольких серверах. | [#89](https://github.com/Rabb1tof/arivo/issues/89) · [#90](https://github.com/Rabb1tof/arivo/issues/90) · [#93](https://github.com/Rabb1tof/arivo/issues/93) |
| 8. Диагностика | Уведомления о входах, разбор отказа по учётной записи, адресу и порту. | [#91](https://github.com/Rabb1tof/arivo/issues/91) · [#92](https://github.com/Rabb1tof/arivo/issues/92) |
| 9. Дополнительная защита | Второй фактор SSH, Fail2ban и защищённый терминал с отдельными разрешениями. | [#94](https://github.com/Rabb1tof/arivo/issues/94) · [#95](https://github.com/Rabb1tof/arivo/issues/95) · [#96](https://github.com/Rabb1tof/arivo/issues/96) |
| 10. Повторное ревью | Регрессионные сценарии ниже, затем независимая проверка панели и исправлений. | [#117](https://github.com/Rabb1tof/arivo/issues/117) |
| 11. Выпуск | Навигация в документации, проверка обновления и сценариев на ПК и телефоне, единый подписанный предрелиз. | [#86](https://github.com/Rabb1tof/arivo/issues/86) · [#87](https://github.com/Rabb1tof/arivo/issues/87) |

### Что проверяем после 0.17.0-rc.1

[Подготовка к обновлению и сценарии проверки 0.18.0](review-0.18.ru.md)

| Область | Сценарии | Задачи |
| --- | --- | --- |
| Проекты и публикация | Старая вкладка, первый запуск, образ Git Compose, восстановление маршрута | [#98](https://github.com/Rabb1tof/arivo/issues/98) · [#101](https://github.com/Rabb1tof/arivo/issues/101) · [#102](https://github.com/Rabb1tof/arivo/issues/102) · [#105](https://github.com/Rabb1tof/arivo/issues/105) |
| Копии | Полнота восстановления, назначение и простой, большой индекс, критерии готовности | [#99](https://github.com/Rabb1tof/arivo/issues/99) · [#100](https://github.com/Rabb1tof/arivo/issues/100) · [#111](https://github.com/Rabb1tof/arivo/issues/111) · [#113](https://github.com/Rabb1tof/arivo/issues/113) |
| Перенос | Проверка публикации до остановки источника, сохранность данных при очистке | [#104](https://github.com/Rabb1tof/arivo/issues/104) · [#106](https://github.com/Rabb1tof/arivo/issues/106) |
| Обслуживание | Завершение шага очереди, версия для отката, пропуск обновления конкретного образа | [#103](https://github.com/Rabb1tof/arivo/issues/103) · [#107](https://github.com/Rabb1tof/arivo/issues/107) · [#108](https://github.com/Rabb1tof/arivo/issues/108) |
| Мониторинг | Неполные данные Docker, единые статусы, проверки отозванного узла | [#109](https://github.com/Rabb1tof/arivo/issues/109) · [#110](https://github.com/Rabb1tof/arivo/issues/110) · [#112](https://github.com/Rabb1tof/arivo/issues/112) |
| Клиенты | Закрытие формы во время выдачи, локальные ограничения сервера | [#114](https://github.com/Rabb1tof/arivo/issues/114) · [#115](https://github.com/Rabb1tof/arivo/issues/115) |

### До стабильного выпуска

Решение по составу поставляемых сборок Caddy отложено до отдельной проверки [#116](https://github.com/Rabb1tof/arivo/issues/116). Предрелиз не разрешает публикацию в стабильный канал.

## Предыдущие этапы

## [0.11.0](https://github.com/Rabb1tof/arivo/milestone/8)

В **Обслуживание → Обновления** можно выбрать подписанный предрелиз. В системных пакетах видны ход и результат проверки. Раздел безопасности различает остановленные инстансы и ошибки. Обновлены колокольчик, журнал обращений, подключение GitHub и ключ для одного репозитория.

[#51](https://github.com/Rabb1tof/arivo/issues/51) · [#52](https://github.com/Rabb1tof/arivo/issues/52) · [#53](https://github.com/Rabb1tof/arivo/issues/53) · [#54](https://github.com/Rabb1tof/arivo/issues/54) · [#55](https://github.com/Rabb1tof/arivo/issues/55) · [#56](https://github.com/Rabb1tof/arivo/issues/56) · [#57](https://github.com/Rabb1tof/arivo/issues/57)

## [0.11.1](https://github.com/Rabb1tof/arivo/milestone/15)

Мастер проверяет Git и инструменты Docker. В разделе дисков можно установить smartmontools. В карточке инстанса доступно обновление зависимостей из готового коммита или образа.

[#58](https://github.com/Rabb1tof/arivo/issues/58) · [#59](https://github.com/Rabb1tof/arivo/issues/59)

## [0.11.2](https://github.com/Rabb1tof/arivo/milestone/16)

В **Зависимостях** можно подготовить изменения в новой ветке Git. Создание ветки и развёртывание проверенного коммита требуют отдельных решений.

[#60](https://github.com/Rabb1tof/arivo/issues/60)

## [0.12.0](https://github.com/Rabb1tof/arivo/milestone/9)

В инфраструктуре видна карта сервисов и связи между ними. В карточке сервера можно выдать временный доступ по SSH.

[#33](https://github.com/Rabb1tof/arivo/issues/33) · [#34](https://github.com/Rabb1tof/arivo/issues/34)

## [0.12.1](https://github.com/Rabb1tof/arivo/milestone/17)

В **Настройках** управляют участниками и группами Arivo. В карточке сервера отдельно управляют пользователями и группами Linux.

[#61](https://github.com/Rabb1tof/arivo/issues/61) · [#62](https://github.com/Rabb1tof/arivo/issues/62)

## [0.13.0](https://github.com/Rabb1tof/arivo/milestone/10)

Можно сравнить состояние узла с профилем, просмотреть отклонения, настроить реакции на события и план обслуживания.

[#36](https://github.com/Rabb1tof/arivo/issues/36) · [#37](https://github.com/Rabb1tof/arivo/issues/37) · [#38](https://github.com/Rabb1tof/arivo/issues/38)

## [0.14.0](https://github.com/Rabb1tof/arivo/milestone/11)

Перенос инстанса на другой сервер включает проверку данных, запуска и возможность вернуться к исходному экземпляру.

[#35](https://github.com/Rabb1tof/arivo/issues/35)

## [0.15.0](https://github.com/Rabb1tof/arivo/milestone/12)

Из инстанса можно сохранить личный шаблон. В мастере появились профили запуска приложений и ботов без открытого порта.

[#39](https://github.com/Rabb1tof/arivo/issues/39) · [#40](https://github.com/Rabb1tof/arivo/issues/40)

## [0.16.0](https://github.com/Rabb1tof/arivo/milestone/13)

В каталоге предусмотрены Headscale и AdGuard Home. При настройке проверяются HTTPS, занятость портов и границы доступа к DNS.

[#41](https://github.com/Rabb1tof/arivo/issues/41) · [#42](https://github.com/Rabb1tof/arivo/issues/42)

## [0.17.0](https://github.com/Rabb1tof/arivo/milestone/14)

В карточке VPN или прокси можно управлять клиентским доступом. Первый набор охватывает ключи Outline, узлы и приглашения Headscale.

В этот же этап входят [выбор прав на каждом сервере и комплект инструментов](server-permissions.ru.md), подтверждение изменений запуска и срок ключей API и MCP. Два прохода ревью охватывают обновление с сохранением доступа, остановку служб, работу копий и расписаний, повторную сверку после обрыва связи и замеры производительности. [Проверки перед выпуском](review-0.17.ru.md).

[#43](https://github.com/Rabb1tof/arivo/issues/43)

## Как читать приоритеты

- **P0** — основные действия ближайших выпусков и ошибки, мешающие работе.
- **P1** — следующие основные возможности и общие механизмы.
- **P2** — расширение управления сервером, диагностики и безопасности.
- **P3** — функции, которым нужна готовность нескольких связанных частей.
- **P4** — дополнительные сценарии для отдельных задач.

Точную очередь определяют этапы и зависимости между задачами. Например, для управления пользователями Linux нужен механизм ограниченного доступа на сервер, поэтому временный SSH-доступ идёт раньше.
