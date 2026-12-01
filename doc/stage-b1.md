# Первый срез B1: safety journal

Реализован внутренний `dutkit-core::storage::SafetyJournal`, не рабочий daemon
или публичный jobs API. Решения: [ADR 0003](adr/0003-sqlite-safety-journal.md).
Этот документ описывает первый storage-срез. В следующем срезе добавлены
[групповые leases/TTL](group-leases.md), но полный B1 ещё не реализован/не принят.

## Гарантии текущего kernel

- Файловая SQLite, application/schema markers, integrity/FK checks; чужие БД,
  future schema и несовпадающая topology не мигрируются. Сообщения ошибок не
  содержат SQLite diagnostics, абсолютных путей или исходных значений.
- Единственный runtime через lifetime EXCLUSIVE connection. Номер startup epoch
  durable и не переиспользуется; job IDs — идентификаторы, не credentials.
- `record_queued`, `record_started`, `record_finished`, `cancel_queued` меняют
  только журнал. Очередь резервирует группу; другой интерфейс той же группы
  получает BUSY, другая группа может иметь свой job. Это **не acquire lease**.
- Владелец job сверяется с trusted principal из `JournalContext`; контекст не
  deserializable input. Authentication/roles/leases/identity обязана проверить
  будущая orchestration до dispatch. Completion поступает только от доверенного
  адаптера, не от HTTP/MCP клиента.
- Дубликат start не даёт нового разрешения; running cancellation возвращает
  BUSY и сохраняет reservation. Только queued cancellation может завершиться
  без подтверждения адаптера.
- Неопределённый результат/неуспешный cleanup сохраняет group block. Рестарт
  превращает все queued/running в `outcome_unknown`; старый start/late success
  не оживляет job. Повторный рестарт сохраняет первоначальный block/revision.
- Job transition, block и audit event фиксируются одной транзакцией. Отказ
  audit не оставляет частично освобождённую группу или фиктивно начатый job.
- Audit принимает только типизированные metadata: UTC Unix milliseconds,
  request/principal/job/device/group IDs, action/result и длительность bookkeeping.
  Device selectors, identities и UART payload в таблицу audit не поступают.
  Recovery audit отмечен как system action (без притворного principal/request).
- Новые Unix DB-файлы создаются owner-only (`0600`), файлы существующей БД не
  chmod'ятся. Тестовые БД — только disposable directories в ignored `target/`.

## Проверки и TDD evidence

Новые тесты: `crates/dutkit-core/tests/safety_journal.rs`.

```sh
cargo test -p dutkit-core --test safety_journal --locked
python3 .agents/scripts/check.py
python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'
cargo build --workspace --release --locked
```

Изначально target дал compile RED E0432 для отсутствующего storage. После
реализации обнаружена неверная классификация SQLITE_BUSY до BEGIN; исправлена
обработка startup PRAGMA errors. Отдельные runtime RED-регрессии подтвердили:
`LIKE 'sqlite_%'` ошибочно принимал чужую таблицу `sqliteforeign` за внутреннюю;
необходимость FK checks до recovery; небезопасные default `0644` права нового файла.
Исправлены literal-prefix GLOB, startup проверки и атомарное создание файла `0600`.
После исправлений все 21 storage tests прошли на Linux x86_64 / Rust 1.88.0.
Финальные проверки на этом хосте: полный gate (fmt/Clippy/48 Rust tests),
4 теста самого gate, release build с bundled SQLite и `git diff --check` прошли.

Есть настоящий subprocess test: child фиксирует start и делает process::exit,
без Rust destructors, не исполняя hardware I/O; parent проверяет recovery/block.
Есть SQLite trigger fault injection на записи audit/start/finish/recovery и
проверка rollback. Это не тест внезапного отключения питания или физической платы.

## Ограничения / следующий срез

- Leases/TTL, membership/capability/observation snapshots и policy → lease →
  durable start реализованы в [lease-срезе](group-leases.md); bounded mock-read
  подключён через [worker](mock-worker.md). Real hardware dispatch/stop и runtime timeout не реализованы.
- Нет operator socket/peer authentication/reconciliation/unlock, HTTP/MCP или CLI
  команд; оба бинарника всё ещё явные failure stubs. Mock I/O работает только через library runtime/tests.
- Нет публичного создания UART test jobs, deduplication semantics после потери
  ответа или автоматических retries. Это не согласовано одним storage-контрактом.
- Audit пока только для успешных durable transitions и recovery: нет полного
  security-denial audit, approval reference, physical operation duration,
  pagination, retention/rotation. Внутренний audit_events нельзя выдавать remote
  без авторизации и ограничения объёма.
- DB migration/rollback/backup, runtime-dir permissions/ownership и production
  filesystem checks, актуальность/security audit dependencies — отдельные задачи.
- ARM, CI, real MCP client, SSH/hardware не проверены; coverage не измерен.

Следующий шаг: согласованное локальное reconciliation и решения authentication /
MCP client compatibility перед транспортами. Worker/mock-read уже реализован;
expiry/release не обходят reservation или recovery block в проверенном срезе.
