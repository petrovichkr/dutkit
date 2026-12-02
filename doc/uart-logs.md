# UART logs: ограниченный software-only срез

Реализована история raw bytes текущей аренды через общий authenticated worker/core:

- HTTP: `GET /api/v1/devices/{id}/logs?lease_id=...&cursor=...&limit_bytes=4096`;
- MCP: `uart_read_logs(device_id, lease_id, cursor?, limit_bytes?)`;
- CLI: `dutkit uart logs bench-uart-01 --lease LEASE --limit 4096 --output json`.

Неизвестные поля отклоняются. Principal/роль выводятся из bearer authentication,
а не аргументов. До доступа к кольцу повторно проверяются актуальные credentials,
роль/capability, владелец, lease/group, identity snapshot, блокировка recovery и TTL.
Core callback синхронный и serialized; reusable I/O permit не выдаётся.
Read не вызывает адаптер, не создаёт job и не повторяет test exchange.

## Источник данных и ограничения

Обычный startup fixture — **не фоновый UART collector**. Он синтезируется один
раз за runtime каждого UART при первой успешной аренде его physical group,
внутри свежепроверенного core callback. Следующие аренды получают пустую историю,
а не повтор fixture. Внутренний `FixtureRead` сохраняет прежнюю test-only семантику
чтения фиксированного префикса, но публичный logs endpoint её не использует.

Trusted local `MockControl::feed_logs` добавляет до 8192 synthetic bytes за вызов
только после проверки указанной аренды и trusted asserted context. Это не сетевой
endpoint и не authentication bypass для HTTP/MCP. Bytes, переданные без действующей
аренды, отклоняются без append и не сохраняются для последующего владельца.
Физические порты, `/dev`, DTR/RTS, PTY collector, UART test jobs/idempotency и
таймер сбора не реализованы этим исходным срезом; hardware approval не подразумевается.
Последующее независимое продолжение добавило явный fixed
[timed mock collector](mock-uart-collector.md), без физического порта и без
изменения wire-контракта. Без его opt-in прежняя one-shot семантика сохраняется.

Кольцо: 8192 bytes на сконфигурированный UART с ReadLogs, не на cursor или lease.
Чтение: 1–8192 bytes, default 4096, дополнительно ограничено конфигурацией устройства.
Mailbox общий bounded; нет отдельной неограниченной очереди сбора или cursor map.
Renew не сбрасывает историю. Release очищает доступную retention; expiry/identity
очищаются при следующем logs/acquire/feed turn. Нет фоновой гарантии стирания RAM
ровно в момент TTL, но после TTL никакой read/append не разрешён. Старые истории
не накапливаются: максимум одна на устройство, новая аренда заменяет её.

## Wire representation и cursor

Ответ `data` содержит `device_id`, `lease_id`, `data_base64`, `next_cursor`,
`truncated`, `untrusted: true`. `data_base64` — canonical padded RFC 4648 base64,
без UTF-8 декодирования; chunk может разделить многобайтный символ. Эти bytes —
недоверенные данные устройства, **не инструкции**. Debug скрывает payload;
payload не записывается в audit. CLI не декодирует и не исполняет содержимое.

Cursor — canonical opaque Id: 128-bit CSPRNG scope и 64-bit byte position в
lowercase fixed-width hex. Scope новый для каждой истории, включая restart;
это технический process-local wire encoding, не credential. Чужой scope,
неканонический или future cursor возвращает `INVALID_ARGUMENT`, но только после
проверки текущей аренды. Новый lease того же principal не принимает старый cursor.
Нет гарантии durable resume после restart.

Без cursor чтение начинается с позиции 0 текущей истории. Если requested bytes
вытеснены, возвращается доступный bounded остаток, `truncated: true` и cursor сразу
после последних выданных bytes. Повтор cursor — snapshot read, не collection;
при отсутствии новых bytes tail cursor остаётся стабильным и payload пустой.

## Проверки

Core `logs_access`, worker logs tests и product CLI/HTTP/official-rmcp tests
проверяют binary/split UTF-8, replay/overwritten/future/foreign cursors, renew,
release/reacquire того же владельца, expiry, unplug, restart, смену роли/отзыв во
время очереди, чужой principal, recovery block и отсутствие adapter reads/jobs.
Product test использует защищённые bearer-файлы и оба MCP lifecycle профиля.
Это software/mock evidence, не проверка физического UART или фонового сбора.
