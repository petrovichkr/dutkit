# UART test exchange: mock job с idempotency key

Software-only реализация [ADR 0008](adr/0008-uart-exchange-jobs.md), не разрешение
физического UART. Read logs остаётся отдельной операцией и не создаёт exchange jobs.

## Контракт

- HTTP: `POST /api/v1/uart/test-exchange`.
- MCP: `uart_test_exchange`.
- CLI: `dutkit uart test-exchange DEVICE --lease-id LEASE --profile mock-loopback-v1
  --idempotency-key KEY --timeout-ms 1000`.

Строгий DTO: `device_id`, `lease_id`, `test_profile_id`, обязательный
`idempotency_key`, `timeout_ms` 100–5000 (default 1000). Нет аргументов owner,
payload, command или path. Principal/current role берутся из authentication.
Ответ — обычный `JobOutput`; новый job возвращается в состоянии `queued` до I/O.
Состояние и owner-only cancellation доступны через существующие jobs API/CLI/MCP.

Ключ сохраняется атомарно вместе с queued job. Тот же principal/key/exact logical
parameters возвращает исходный job; изменённые параметры отвергаются. Default
timeout и явно заданный 1000 эквивалентны. Ключи разных principals независимы,
но физическая группа по-прежнему не допускает конфликтующих работ.
Ключ не credential; current policy проверяется и для повторного запроса.
Записи ключей автоматически не удаляются, включая canceled/failed/unknown jobs.
После потери ответа CLI не делает автоматического повтора. Явное обращение с тем
же ключом может найти старую job, но не разрешает новый side effect.

## Явный mock opt-in

В защищённом administrator fixture JSON у UART допускается:

```json
{"device_id":"bench-uart-01","identity":"mock-uart","bytes":[],"test_profiles":["mock-loopback-v1"]}
```

По умолчанию список пуст: наличие capability само по себе не включает профиль.
Неизвестный/дублированный профиль или профиль на non-UART отвергается до открытия
SQLite. В конфигурации устройства дополнительно нужна `approved_test_exchange`;
fixture не повышает capabilities или роль клиента.

Единственная реализация — фиксированный PING roundtrip через bounded in-memory
loopback. Отдельный счётчик exchange attempts не включает fixture reads. Нет
`/dev`, внешнего процесса, реального write, изменения DTR/RTS или произвольного
профиля. Immediate mock timeout известен как safe stopped и даёт failed job;
uncertain mock fault даёт `outcome_unknown` с сохраняемой блокировкой группы.
Эту классификацию нельзя переносить на реальный UART timeout.

## Scheduling и failure semantics

SQLite/core/адаптер остаются на одном serialized worker thread. После durable
queue worker сохраняет bounded pending record с исходным generation-bound
AuthTicket, отправляет queued reply и выполняет работу в следующем worker turn.
Mailbox-команды, включая queued cancel, имеют приоритет; после не более capacity
команд исполняется одна pending job, чтобы постоянный ingress не вызвал starvation.
Pending queue ограничена mailbox capacity (1–64). Full admission не оставляет
новую durable job без запланированного исполнения. Duplicate pending key может
разрешиться и при заполненном pending queue, без нового execution slot.

Actual dispatch повторно проверяет authentication generation/current policy и
core lease/group/capability/identity/TTL. Cleanup authority из durable owner может
лишь отменить ещё queued job после отзыва, но не разрешить I/O. Потеря submit reply
не удаляет уже созданную pending job. `created: false` никогда не перепланирует её.
Durable dispatch marker и завершение принадлежат exchange kernel, не read API.
При невозможности безопасного settlement worker останавливается; restart recovery
делает незавершённую job unknown и сохраняет group block. Автоматического restart
или повторного обмена нет. Payload не выдаётся в job status и не пишется в audit.

Прототипная SQLite schema 3 несовместима со старой schema 2: нет молчаливой
миграции/удаления runtime DB; повторный запуск со старой DB требует отдельного
явного плана. Это ограничение не исправляют удалением пользовательских данных.

## Проверки

Новые protocol/adapter/worker tests проверяют strict DTO, opt-in, отсутствие
capability elevation, separate attempts, queued auth/TTL/cancel checks, lost reply,
same-key capacity 1, timeout/uncertainty, crash после mock I/O и restart без replay.
Product test использует реальные защищённые credentials, HTTP CLI и official rmcp:
конкурентные CLI/MCP same-key submissions дают одну job/один exchange; ownership,
изменённые параметры и независимые principal keys проверяются отдельно.
Это mock/software evidence, не проверка физического UART.
