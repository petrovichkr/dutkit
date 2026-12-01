# Serialized worker и ограниченный mock-read

В `dutkitd::worker` добавлен внутренний runtime: выделенный OS thread владеет
GatewayCore, SQLite и mock-адаптерами. Async handles используют bounded Tokio
mpsc и oneshot, не выполняя SQLite или adapter read на async executor.
Это библиотечный срез, **не запущенный HTTP/MCP daemon**; бинарники пока failure stubs.

## Границы

- Backend только mock: fixtures задаются явно доверенным startup-кодом. Нет
  автоматического открытия `/dev`, discovery, fallback на реальные порты или
  аппаратных процессов. Устройство без fixture остаётся offline.
- Проверка fixtures до открытия БД: известные/уникальные IDs, валидная mock
  identity, до 1 MiB bytes на UART; non-UART fixture не содержит payload.
- Mailbox 1–64 pending commands; полная очередь даёт RATE_LIMITED без admission,
  закрытая — Closed. Это не полный transport rate limiter/connection quota.
- `MockClient` содержит только acquire/renew/release, fixture read и owner job
  status/cancel. `MockControl` — отдельная локальная capability для fake
  identity/fault injection и диагностики, **не operator socket и не remote API**.
  HTTP/MCP handlers не должны получать control, Completion или прямой adapter.
- Fixture read — ограниченный binary prefix, не ring buffer/UART cursor API.
  Limit 1–8192 и configured max_read_bytes проверяет общий core; неизвестный
  logical ID даёт NOT_FOUND. Bytes помечены untrusted типом и скрыты в Debug.

## Сериализация и settlement

1. Core проверяет request policy/bounds, затем worker обновляет mock observations.
2. Queue job + lease binding, durable start, повторная проверка наблюдений.
3. `GatewayCore::dispatch_read` проверяет owner/current-role assertion,
   lease/epoch/group/snapshot/TTL в транзакции. **После commit ещё раз проверяет
   monotonic TTL** и вызывает доверенный synchronous read callback под тем же
   exclusive borrow. Между проверкой и callback нет await или обработки другой команды.
4. Worker фиксирует safe completion либо persistent unknown/block, затем отвечает.
   Клиент не может прислать Completion. Output не возвращается при ошибке commit.

Известный pre-dispatch отказ не выполняет adapter read; queued job отменяется,
running-but-not-dispatched может завершиться safe failure. Неопределённость
identity/storage не маскируется как cleanup. Timeout синтетического immediate
mock безопасно завершён по его контракту; **это нельзя переносить на настоящий UART**.

Dropped reply не считается stop, cancellation, release или replay: одна принятая
операция всё равно должна получить durable settlement. Потеря worker после
admission возвращает OutcomeUnknown, без автоматического повтора/перезапуска.
При рестарте unfinished job сохраняет блокировку группы по правилам journal.

Shutdown закрывает admission и дренирует принятые команды. `Drop` только
неблокирующе запрашивает stop; для controlled restart нужен `shutdown().await`.
Результат shutdown (включая потерю worker при unwind) становится доступен только
после уничтожения core/SQLite. Panic boundary не ремонтирует и не переиспользует state.
Процесс abort/power loss и реальные uninterruptible adapters этим не тестировались.

## Проверки

- `crates/dutkitd/tests/mock_worker.rs`: async client → dedicated worker → core
  → SQLite + mock read → durable completion, без сетевого транспорта.
- `crates/dutkitd/src/worker/tests.rs`: test-only barriers/crash hooks, которые
  не компилируются в release и не являются control API.
- `crates/dutkit-core/tests/group_leases.rs`: callback не вызывается при TTL,
  пересечённом после validation commit, и при чужом principal/role downgrade.

TDD: missing dispatch_read/worker дали compile RED. Runtime RED worker-loss test
выявил AlreadyOwned на немедленном restart: completion sender разрушался раньше
SQLite. Теперь он живёт вне unwind boundary и закрывается после state teardown.
Отдельный RED unknown-device test исправил DEVICE_OFFLINE на NOT_FOUND; bounds
и logical validation перенесены в общий core. Проверки без retry/sleep.

Tokio pinned 1.54.1 (registry MSRV 1.85), проверяется на проектном Rust 1.88.0.
Production features пока только sync, test runtime/macros — dev features.
На Linux x86_64 / Rust 1.88.0 прошли полный gate (fmt/Clippy/96 Rust tests),
4 теста gate, locked release build и `git diff --check`. Детали:
[handoff 0006](../.agents/handoffs/0006-mock-worker.md).

## Ещё не реализовано

Credential authentication/provisioning/revocation и свежесть context в очереди;
реальные MCP clients/Streamable HTTP, HTTP/CLI, UART collector/cursors/privacy,
test-exchange jobs/idempotency, operator peer credentials/approval/unlock,
hardware timeouts/cancellation и production filesystem/dependency audit.
AccessContext остаётся доверенным assertion, не доказательством аутентификации.
PoC и полный B1 не приняты. Публикация/push до приёмки PoC запрещены.
