# План предрелизов Arivo

Версия ведёт к этапу в GitHub, номер задачи — к описанию сценария и критериям проверки. Состояние этапа смотрите по открытым задачам. Закрытая задача означает, что реализация проверена и вошла в общую ветку. Доступные для установки сборки перечислены в [выпусках](https://github.com/Rabb1tof/arivo/releases).

Все публикуемые сборки этого цикла — предрелизы. Этапы 0.15.0 и 0.16.0 объединены через отдельные PR без установочных выпусков. Их функции входят в накопительную 0.17.0. [Порядок установки и выбор канала](release-channels.md).

## [0.18.0 · Серверы, доступ и SSH](https://github.com/Rabb1tof/arivo/milestone/18)

Один накопительный предрелиз объединяет управление серверами, работу с SSH и обновлённую документацию. Этапы ниже задают порядок работы. Отдельно устанавливать промежуточные версии не требуется.

| Этап | Результат | Задачи |
| --- | --- | --- |
| 1. Серверы | Выбор сервера вверху меню, отдельный список и быстрые действия. Для одного сервера показатели отображаются один раз. | [#73](https://github.com/Rabb1tof/arivo/issues/73) · [#74](https://github.com/Rabb1tof/arivo/issues/74) |
| 2. Доступ | Создание пользователя и основной группы Linux, разделение прав команды Arivo и клиентов приложений. | [#75](https://github.com/Rabb1tof/arivo/issues/75) · [#76](https://github.com/Rabb1tof/arivo/issues/76) |
| 3. Понятные действия | Обновление из «О панели», подключение Git, уведомления, последствия отключения агентов и других важных операций. | [#77](https://github.com/Rabb1tof/arivo/issues/77) · [#78](https://github.com/Rabb1tof/arivo/issues/78) · [#88](https://github.com/Rabb1tof/arivo/issues/88) |
| 4. Подготовка SSH | Отдельное разрешение администратора, проверка правил, резервный вход и локальный откат без связи с панелью. | [#85](https://github.com/Rabb1tof/arivo/issues/85) · [#81](https://github.com/Rabb1tof/arivo/issues/81) |
| 5. Выдача доступа | Выбор учётной записи, генерация и загрузка ключей, срок и ограничения по адресу, пароль Linux и правила входа. | [#79](https://github.com/Rabb1tof/arivo/issues/79) · [#80](https://github.com/Rabb1tof/arivo/issues/80) · [#82](https://github.com/Rabb1tof/arivo/issues/82) |
| 6. Администрирование | Ограничения для пользователей и групп, защита root, порт SSH и управление подтверждёнными сеансами. | [#83](https://github.com/Rabb1tof/arivo/issues/83) · [#84](https://github.com/Rabb1tof/arivo/issues/84) |
| 7. Выпуск | Навигация в документации, проверка обновления и сценариев на ПК и телефоне, единый подписанный предрелиз. | [#86](https://github.com/Rabb1tof/arivo/issues/86) · [#87](https://github.com/Rabb1tof/arivo/issues/87) |

## Идеи без назначенной версии

Это отдельные предложения. Состояние и критерии каждого описаны в задаче.

- **P2** · [#89](https://github.com/Rabb1tof/arivo/issues/89) Хранить публичные SSH-ключи в профиле и назначать на разные серверы.
- **P3** · [#90](https://github.com/Rabb1tof/arivo/issues/90) Приглашать получателя SSH-доступа по одноразовой ссылке.
- **P2** · [#91](https://github.com/Rabb1tof/arivo/issues/91) Отправлять уведомления о событиях входа SSH и истечении ключей.
- **P2** · [#92](https://github.com/Rabb1tof/arivo/issues/92) Диагностировать причины отказа SSH для конкретного пользователя и адреса.
- **P3** · [#93](https://github.com/Rabb1tof/arivo/issues/93) Сверять и массово отзывать выданный через Arivo SSH-доступ.
- **P3** · [#94](https://github.com/Rabb1tof/arivo/issues/94) Настраивать второй фактор SSH с резервным способом входа.
- **P3** · [#95](https://github.com/Rabb1tof/arivo/issues/95) Интегрировать Fail2ban для защиты SSH и объяснения блокировок.
- **P4** · [#96](https://github.com/Rabb1tof/arivo/issues/96) Оценить встроенный веб-терминал и требования к изоляции.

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

В этот же этап входят [выбор прав на каждом сервере и комплект инструментов](server-permissions.md), подтверждение изменений запуска и срок ключей API и MCP. Два прохода ревью охватывают обновление с сохранением доступа, остановку служб, работу копий и расписаний, повторную сверку после обрыва связи и замеры производительности. [Проверки перед выпуском](review-0.17.md).

[#43](https://github.com/Rabb1tof/arivo/issues/43)

## Как читать приоритеты

- **P0** — основные действия ближайших выпусков и ошибки, мешающие работе.
- **P1** — следующие основные возможности и общие механизмы.
- **P2** — расширение управления сервером, диагностики и безопасности.
- **P3** — функции, которым нужна готовность нескольких связанных частей.
- **P4** — дополнительные сценарии для отдельных задач.

Точную очередь определяют этапы и зависимости между задачами. Например, для управления пользователями Linux нужен механизм ограниченного доступа на сервер, поэтому временный SSH-доступ идёт раньше.
