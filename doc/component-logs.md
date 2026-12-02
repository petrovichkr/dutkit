# Локальные журналы компонентов: ограниченный transport-срез

```sh
dutkit --output json logs --component transport --topology /private/topology.toml --host compute --limit 50
```

Команда читает **только журнал текущей машины** с обычными правами вызывающего
пользователя. `--host` выбирает защищённый TOML review plan, но не доказывает,
что выбранный хост — текущая машина. Нет SSH, API, credentials, sudo, установки,
запуска, перезапуска или изменения служб. `gateway` и `hardware` пока возвращают
`INVALID_ARGUMENT` (exit 2) до чтения плана и запуска процессов.

Разрешены только точные имена файлов `systemd/dutkit-*.service`, присутствующие
в generated files выбранного плана: ASCII alphanumeric/`_`/`-`, максимум 240
байт, до 32 уникальных units. Небезопасные имена и дубликаты отвергаются.
Имена не угадываются; установка и владение существующими службами не проверяются.
Если транспортных units нет, успешный ответ содержит `no_transport_units: true`
и пустой список; процесс не запускается.

Единственный production-процесс — `/usr/bin/journalctl` с фиксированными
`--no-pager --output=json --quiet --lines=N --unit=...`. `N` — 1–200,
по умолчанию 50, суммарно по всем units. Окружение очищено, остаются только
статические PATH/LANG/LC_ALL; stdin закрыт. stdout/stderr читаются параллельно,
каждый ограничен 64 KiB; процесс ограничен двумя секундами, при превышении
лимита принудительно завершается с ограниченным ожиданием reap.

## Без raw MESSAGE

Каждая запись содержит только `unit`, `realtime_us`, необязательный `priority`
(0–7) и статический `event`. Не выдаются MESSAGE, длина сообщения, cursor,
boot ID, hostname, PID/UID, пути, credentials и UART payload — даже если они
встретились в сообщении или stderr. Неизвестные поля JSON игнорируются;
дубликаты известных полей, неоднозначные типы, неверные timestamps, записи
других units и невалидный JSON приводят к общей статической ошибке без
частичного результата. Timestamp — ненулевое каноническое decimal u64.

Источник повторно проверяется: `_SYSTEMD_UNIT` должен точно совпадать с
разрешённым unit; либо `UNIT` должен совпадать при `_PID="1"`, `_UID="0"`.
Противоречащие claims выбранных units отвергаются. Для PID1 manager records
известные systemd MESSAGE_ID классифицируются как `unit_starting`, `unit_started`,
`unit_stopping`, `unit_stopped`, `unit_failed`. Это события, не текущий health.
`unit_failed` включает failed start job и unit failure result. Значения ID сверены
с [systemd v257 sd-messages.h](https://github.com/systemd/systemd/blob/v257/src/systemd/sd-messages.h).
Прочие сообщения, binary MESSAGE и сообщения более 4096 байт возвращают только
`message_suppressed`. SSH text matching в этом первом срезе отсутствует.

## Ограниченность видимости

Ответ всегда отмечает `visible_entries_only: true`, `history_complete: false`,
`untrusted: true`, `local_machine_only: true`, `remote_host_verified: false`,
`installed_ownership_verified: false`, `os_journal_permissions_used: true`,
`raw_messages_included: false`, `services_changed: false`.
Scope — `local_transport_journal_metadata`.

Пустой журнал при exit 0 не означает полной видимости или исправности transport.
Непустой stderr скрывается целиком и отмечается `diagnostics_suppressed: true`;
это предупреждение о подавленной диагностике, не доказательство отсутствия
permission problems. Ненулевой exit, timeout и overflow — общая статическая
ошибка `INVALID_ARGUMENT`, exit 2. Нет follow/cursor/since или raw-режима.

Unit и CLI tests используют injected records и собственный fixture process,
не читают журнал разработческого хоста. В одноразовой Debian 13 VM
(`report.json`: `/tmp/opencode/dutkit-vm-6ctu7r11/report.json`) root получил
8 metadata-записей только выбранного generated unit; непривилегированный
пользователь получил пустое видимое представление без изменения групп.
Шесть недопустимых запросов отклонены; файлы, состояния служб и listeners
не изменились. Raw messages не экспортировались. Тест использовал вручную
установленный unit и не является приёмкой `setup --apply`.
