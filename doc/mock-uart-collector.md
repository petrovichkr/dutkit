# Timed mock UART collector

Ограниченный software-only срез C: фоновый **synthetic mock**, не физический
UART, PTY reader или завершение этапа C. Публичный HTTP/MCP/CLI logs/cursor
контракт и основной TOML config не изменены.

## Явный opt-in

В защищённом локальном JSON fixtures файле startup разрешён единственный источник:

```json
{
  "schema_version": 1,
  "devices": [{
    "device_id": "bench-uart-01",
    "identity": "synthetic-uart",
    "bytes": [],
    "log_source": "mock-uart-ticks-v1"
  }]
}
```

Источник допустим только для UART с настроенной capability `read_logs` и пустым
`bytes`. Неизвестный профиль, параметры/объекты вместо имени, неверный kind,
отсутствие capability и сочетание с непустым fixture отклоняются до открытия
SQLite. Произвольные payload/path/command/period не поддерживаются. `test_profiles`
остаётся независимым opt-in для exchange; collector не выполняет exchange.

Без `log_source` остаётся прежняя one-shot семантика: startup bytes добавляются
один раз при первой аренде за runtime, а не переигрываются при следующей аренде.
Основы wire privacy/cursors описаны в [UART logs](uart-logs.md); утверждения того
исторического документа об отсутствии таймера относятся к прежнему срезу.

## Сбор и изоляция

- Успешный acquire запускает источник с пустой lease-private историей. Первый
  tick — не раньше 100 ms; каждый tick создаёт ровно `[0, 255, 84, 10]`
  (`NUL`, `0xff`, `T`, newline), canonical base64 `AP9UCg==` для одного tick.
- Таймер работает без logs/counter requests на том же единственном OS worker
  thread, который владеет SQLite и adapters. Внутренний current-thread Tokio
  runtime создаётся и запускается **внутри** этого OS thread, не на caller executor.
- Один worker turn добавляет не больше четырёх bytes одного источника. Следующий
  срок считается от завершения turn; пропущенные интервалы не догоняются и не
  переигрываются. При нескольких UART выбирается самый ранний deadline; mailbox
  и pending exchange сохраняют serialized turns и прежний bounded fairness budget.
- Перед **каждым** authenticated tick заново проверяется сохранённый credential-bound
  `AuthTicket`. Authority dispatch lock удерживается на всём synchronous refresh,
  core lease/role/capability/identity/recovery/TTL callback и append. Lease ID или
  snapshot principal/role не заменяет свежую authentication. Trusted-local
  `MockClient` сохраняет отдельно переданный ему asserted context, не используется
  сетевыми handlers и не превращается в remote authentication fallback.
- Renew не меняет источник, историю и cursor scope. Release/expiry, identity/offline
  и другие обнаруженные faults прекращают источник и удаляют retention. Revoke,
  смена credential generation (даже на ту же роль) или unavailable authentication
  делают то же при следующем collector turn. Renew/восстановление credential или
  identity не возобновляет источник: нужна новая intentional acquisition.
- Следующая lease начинает новую историю и новый cursor scope, без прежних bytes.
  Источник — новые in-memory ticks, не очередь ранее прочитанного UART.
- Ring ограничен 8192 bytes. Clock regression/storage failure оставляют core
  fail-closed; отказавший источник не перезапускается. Panic завершает worker по
  существующему unwind path и poisoning authentication. Shutdown прекращает
  collectors, сохраняя drain уже принятых mailbox/pending exchange команд.
- Нет UART jobs, adapter fixture reads, exchange attempts или payload в audit/DB/Debug.
  `MockControl::collection_attempts` — только локальный read-only счётчик успешных
  append turns, без payload/identity и без wire endpoint.

## TDD evidence и границы

Journeys: получать synthetic bytes во время простаивающей live lease; сохранять
историю при renew; не собирать после потери authorization/lease/identity; не
наследовать историю предыдущего владельца. Тесты добавлены до implementation.

- RED checkpoint `0aa1069`: `cargo test -p dutkitd --test collector --locked` —
  intended compile failure: отсутствовали `MockLogSource`, `with_log_source` и
  `collection_attempts`.
- GREEN: тот же test target, private startup JSON и настоящий idle worker timer;
  дополнительные deterministic tests — `worker::collector::tests`. Они проверяют
  renewal, no catch-up, bounded retention, successor cursor/privacy, revoke и
  role generation, exact TTL, offline/drift/fault, clock/journal poisoning и panic.
- Integration проверяет отсутствие jobs/per-tick audit и adapter read/exchange
  attempts. Существующие worker/auth/exchange/API/startup тесты сохраняются.
- Проверено: `cargo test -p dutkitd --test collector --locked` — **3 PASS**;
  `cargo test -p dutkitd --lib worker::collector --locked` — **8 PASS**;
  `python3 .agents/scripts/check.py` — **PASS**, включая repository/docs, fmt,
  workspace all-target Clippy `-D warnings` и locked workspace tests до появления
  параллельного `lifecycle_nested` RED target. Повторный gate сохранил fmt/Clippy
  PASS, но остановился на пяти unrelated failures нового
  `crates/dutkit-core/tests/lifecycle_nested.rs`; collector tests оставались GREEN.

Coverage процент не измерялся; 80% не заявляется. Нет физического UART, DTR/RTS,
host service changes, arbitrary source plugin или hardware acceptance. Полную
native/Docker/client приёмку интегрированной ветки фиксирует родительская сессия.
