# Что перенять из labgrid

Дата исследования: 2026-12-01. Изучены документация, исходники и тесты
`labgrid-project/labgrid` на коммите
[`b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c`](https://github.com/labgrid-project/labgrid/tree/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c)
(2026-11-29). Это снимок основной ветки, а не выбранный стабильный релиз.
Исследование статическое: labgrid и его аппаратные сценарии здесь не запускались.

## Архитектура аналога

`Target` объединяет ресурсы и драйверы. `Resource` описывает доступ к
оборудованию, `ManagedResource` отслеживает его появление и исчезновение.
`Driver` реализует действия через ресурс или протокол нижележащего драйвера.
Bindings образуют статический DAG зависимостей; activation управляет
зависимостями и конфликтами. `Strategy` переводит плату в требуемое состояние.

В удалённом режиме exporter публикует ресурсы, coordinator ведёт реестр и
взаимоисключение, client получает доступ. `Place` собирает ресурсы стенда
через matches, имеет aliases/tags и захватывается целиком. Matches фиксируются
на время захвата. Данные устройств идут непосредственно client → exporter,
минуя coordinator. Текущий control plane использует gRPC; доступны TLS и SSH
proxy. Описания WAMP/Crossbar относятся к старым версиям.

Источники: [overview](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/doc/overview.rst),
[TLS](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/doc/getting_started.rst#enabling-grpc-connection-security).

## Применимость к DutKit

| Наблюдение в labgrid | Решение для нашего проекта | Когда |
|---|---|---|
| Resource / Driver / Protocol разделены | Разделить описание/идентичность устройства, capability и исполняющий адаптер; mock использует тот же контракт | A |
| Place объединяет связанные ресурсы | Явная `physical_resource_group` для UART, probe и других интерфейсов платы; исключение на уровне группы | A–B |
| Matches фиксируются при acquire | Фиксировать состав группы и поколение идентичности в аренде; не расширять активную аренду при hotplug | B–C |
| ManagedResource отслеживает hotplug | Отделить разрешённую конфигурацию от текущего наблюдения; unplug инвалидирует готовность адаптера | C–D |
| Activation учитывает зависимости | Для MVP достаточно явных зависимостей адаптеров; общий plugin/DAG framework отложить | A–D |
| Strategy описывает переход состояния платы | Позже — фиксированные operator profiles и jobs с предусловиями/постусловиями | F |
| Reservation и acquire различаются | TTL lease сейчас; очередь ожидания и подбор по tags позже, отдельным контрактом | После MVP |
| Используются существующие системные инструменты | OpenSSH/systemd/OpenOCD остаются внешними компонентами, как требует спека | E |
| Это библиотека управления, не build/test framework | Артефакты собираются внешним CI; не создавать собственную систему сборки прошивок | Все этапы |

Последний пункт основан на
[design decisions](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/doc/design_decisions.rst).

## Наиболее полезный опыт отказов

### Частичный acquire и неудачный release

В [`coordinator.py`](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/labgrid/remote/coordinator.py#L746)
`_acquire_resources` проверяет занятость, включая orphaned resources, и
освобождает уже захваченные ресурсы при ошибке следующего захвата.
`_release_resources` сохраняет ресурс в списке при ошибке exporter.
Тест `test_coordinator_release_resources_keeps_resource_on_exporter_failure`
в [`test_coordinator.py`](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/tests/test_coordinator.py)
закрепляет этот случай.

Наш вывод: транзакция SQLite обеспечивает атомарность логического захвата,
но не откатывает физическое действие. Ошибка cleanup оставляет группу
заблокированной до reconciliation. Истечение TTL не доказывает освобождение
устройства. Это уточняет §8 исходной спецификации, а не заменяет его.

### Broken state вместо бесконечного перезапуска

В [`ResourceExport`](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/labgrid/remote/exporter.py#L67)
ошибки start/stop устанавливают `broken`, блокируют acquire и дальнейшие
действия polling. Неуспешный release восстанавливает acquired, если polling
не установил иное состояние. Это проверяет
[`test_resource_export_release_restores_acquired_when_poll_fails`](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/tests/test_exporter.py).

Наш вывод: явные `faulted` и `outcome_unknown`, сохранение причины и отдельная
процедура проверки. Не повторять UART test или прошивку после сетевого timeout.
Автоматический restart экспорта из labgrid не переносить буквально:
у нас процессы инфраструктуры принадлежат systemd, а результат операции — core.

### Стабильный serial ещё не гарантирует уникальность

[`USBResource.suggest_match`](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/labgrid/resource/udev.py#L69)
предлагает ID_PATH или serial с номером интерфейса. Для многопортовых USB–UART
также добавляет `port_number` родительского sysfs-узла: несколько портов могут
иметь одинаковые serial, interface и ID_PATH.

Наш вывод: конфигурационный selector должен поддерживать эту детализацию.
При неоднозначности — ошибка, а не первое совпадение. Discovery только предлагает
селекторы; фактическая стабильность проверяется на выбранном оборудовании.

### Идентификатор резервирования не является credential

[Usage](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/doc/usage.rst#L124)
явно объясняет переименование reservation token в ID: это не секрет
аутентификации. В нашем API lease/job ID тоже не предоставляет полномочий;
владелец определяется по аутентифицированному principal.

## Что отличается принципиально

- В labgrid coordinator не проксирует аппаратные операции. Здесь `dutkitd`
  выполняет их сам после policy/lease checks. Прямой RFC2217/GDB/USB/IP —
  отдельный режим вне базового агентского доступа.
- У labgrid есть shell-драйверы и пользовательские Python strategies.
  Здесь расширения — Rust-адаптеры и фиксированные профили операций.
- Наш NAT-сценарий требует исходящего reverse SSH с gateway. Наличие SSH proxy
  в labgrid не доказывает готовность именно этой схемы развёртывания.
- TLS, reservation, identity и authorization — разные механизмы.
  Исследование не является полным аудитом безопасности labgrid; его модель
  доверия нельзя автоматически приравнять к ролям observer/tester/operator.
- Полный coordinator/exporter deployment и scheduler избыточны для одного
  gateway. Несколько gateway потребуют отдельного решения по маршрутизации и
  владению ресурсами; текущая спека такой протокол не определяет.

## Использование исходников

Изучены идеи и тестовые сценарии; исходный код labgrid не перенесён.
[`LICENSE`](https://github.com/labgrid-project/labgrid/blob/b6ae8a9358b1529a88b7fe00e34452cd1d0e4e6c/LICENSE)
указывает LGPL 2.1 или более позднюю версию. Если позже будет принято решение
переносить код, необходимо отдельно учитывать его лицензию и атрибуцию.
