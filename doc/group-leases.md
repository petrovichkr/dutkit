# B1: групповые leases и граница core

`dutkit-core::gateway::GatewayCore<C: Clock>` связывает policy, наблюдения и
SQLite-журнал. Это **не запущенный сервис**: authentication и transports ещё
не подключены. Worker/mock-read добавлен в [следующем срезе](mock-worker.md).
Полный B1 и PoC не приняты.

## Реализованный срез

- `AccessContext` создаётся доверенным authentication-кодом, содержит principal,
  текущую роль и request ID; не десериализуется из аргументов клиента.
- Acquire арендует целую физическую группу атомарно. Snapshot содержит все
  logical member IDs, их capabilities и поколения наблюдений, плюс startup epoch.
  Смена состава группы через reload пока не поддерживается.
- Требуется ready у запрошенного устройства; другие члены группы могут быть
  offline, но любое изменение их наблюдений инвалидирует snapshot всей аренды.
- TTL строго 15–600 с (default 60 из DTO); deadline — process-monotonic ns,
  недействителен при `now >= deadline`. Renew устанавливает `now + ttl`, не
  прибавляет TTL к старому сроку. Внешний UTC response DTO ещё не реализован.
- Renew проверяет владельца, текущую роль и snapshot; release идемпотентен по
  собственной аренде. Role downgrade не мешает безопасному release/cancel, но
  запрещает renew и новые read операции. Lease/job IDs не дают полномочий.
- `queue_read` проверяет policy/lease/snapshot и атомарно связывает job с lease.
  `start_read` повторяет проверки в транзакции durable start. Это внутреннее
  bookkeeping API, не публичное решение о создании UART test jobs.
- Expiry/release запрещают новые операции, но не удаляют queued/running jobs,
  reservation или recovery blocks. Queued work после expiry нужно явно отменить;
  running work остаётся занято до доверенного подтверждения safe completion.
- Любое изменение identity/availability члена группы инвалидирует её активную
  lease; queued/running jobs этой группы получают `outcome_unknown` с сохраняемой
  причиной `observation_changed`. Replug/late success не снимает блокировку.
- Изменения наблюдений и evidence фиксируются до применения нового in-memory
  состояния. При storage error core становится непригодным для дальнейшей работы:
  нельзя продолжить со старой identity после rollback. Backward/out-of-range clock
  тоже останавливает этот runtime; нужен controlled restart/recovery, а не retry I/O.
- В одном startup transaction увеличивается epoch, инвалидируются старые leases,
  восстанавливаются unfinished jobs и сохраняется audit. Clock/generation после
  рестарта могут повториться, но старые grants больше не действуют.
- Lease transitions имеют отдельный metadata-only `lease_audit`; ожидаемый
  доменный отказ не откатывает уже выявленный expiry/invalidation. Любой storage
  failure откатывает транзакцию и останавливает core. Security-denial audit пока неполон.

## Важная граница

Все изменяющие вызовы сериализованы через `&mut GatewayCore`; lease tests используют
один Mutex-owned core. Следующий [mock worker](mock-worker.md) сохранил эту
сериализацию через synchronous callback `dispatch_read`, с повторной проверкой
фактического TTL после validation commit. Это не доказательство hardware dispatch:
для реального адаптера нельзя передавать разрешение в отдельную очередь или
делать await между проверкой и start.
Возврат `start_read` нельзя использовать как переносимый или долговечный I/O permit.
Safe completion — только реальное подтверждение доверенного адаптера, не клиентский
параметр HTTP/MCP. Unlock/operator socket всё ещё отсутствуют.

## Dev DB compatibility

SQLite schema теперь **2**: leases, snapshots, job binding, lease audit и новая
причина блокировки. Prototype schema 1 отклоняется без миграции и без изменения
данных. Автоматически удалять/сбрасывать старую БД нельзя. Реальных runtime DB
проект ещё не развёртывал; тесты используют только новые disposable БД в `target/`.

## TDD и проверки

Новый target `crates/dutkit-core/tests/group_leases.rs` сначала дал compile RED
(нет gateway/ClockInvalid). После реализации: **24 tests PASS** на Linux x86_64 /
Rust 1.88.0; весь workspace — 72 tests. Используются fake clocks, без sleep.
Полный repository gate (документация/fmt/Clippy/72 Rust tests), 4 теста самого
gate, release build и `git diff --check` прошли локально на x86_64.

Проверены: competing clients, чужой principal, downgrade роли, TTL ±1 ns,
renew/release, successor lease, snapshots, restart epoch, queued/running expiry,
cleanup failure, start ↔ release/hotplug, clock overflow/backward, атомарность
job/lease binding, expiry/observation/startup audit fault injection и сохранение schema 1.

```sh
cargo test -p dutkit-core --test group_leases --locked
python3 .agents/scripts/check.py
python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'
cargo build --workspace --release --locked
```

Результаты финального gate/release и ограничения:
[handoff 0005](../.agents/handoffs/0005-group-leases.md).
Нет доказательств actual adapter dispatch/stop, PTY/hardware/SSH, реальных MCP
клиентов, ARM/CI или процента coverage. Запрет публикации до приёмки PoC сохраняется.
