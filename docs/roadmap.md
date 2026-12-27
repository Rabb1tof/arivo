# План предрелизов Arivo

Версия ведёт к этапу в GitHub, номер задачи — к описанию сценария и критериям проверки. Состояние этапа смотрите по открытым задачам. Закрытая задача означает, что реализация проверена и вошла в общую ветку. Доступные для установки сборки перечислены в [выпусках](https://github.com/Rabb1tof/arivo/releases).

Эти версии выходят как предрелизы. [Порядок установки и выбор канала](release-channels.md).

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

[#43](https://github.com/Rabb1tof/arivo/issues/43)

## Как читать приоритеты

- **P0** — основные действия ближайших выпусков и ошибки, мешающие работе.
- **P1** — следующие основные возможности и общие механизмы.
- **P2** — расширение управления сервером, диагностики и безопасности.
- **P3** — функции, которым нужна готовность нескольких связанных частей.
- **P4** — дополнительные сценарии для отдельных задач.

Точную очередь определяют этапы и зависимости между задачами. Например, для управления пользователями Linux нужен механизм ограниченного доступа на сервер, поэтому временный SSH-доступ идёт раньше.
