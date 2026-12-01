# ADR 0003: SQLite safety journal и локальное reconciliation

Статус: **принято владельцем** 2026-12-01 при продолжении после коммита
`3cb34d4`: rusqlite с bundled SQLite и приведённая ниже fail-closed процедура.
Принятие процедуры не означает реализации operator socket или unlock.

## Контекст

Нельзя освобождать физическую группу лишь потому, что истекла аренда, процесс
перезапущен или устройство снова ready. Состояние перед dispatch должно быть
durable; SQLite-транзакция не откатывает внешние физические действия.

## Решение

- Для первого B1-среза: pinned rusqlite 0.37.0, bundled SQLite. Rust 1.88.0
  успешно собирает разрешённый lockfile-граф. Registry metadata актуального
  rusqlite 0.43.0 требует Rust 1.89; 0.37.0 принят как проверяемая PoC-основа,
  не как долгосрочно утверждённая или прошедшая security audit версия.
- Только daemon владеет соединением; storage kernel находится в core.
  При подключении async transport нужен отдельный blocking worker, не вызовы
  синхронного SQLite внутри Tokio executor. Mock-only worker реализован позднее,
  см. [runtime-срез](../mock-worker.md); транспортный authentication ещё отсутствует.
- Один runtime держит SQLite `locking_mode=EXCLUSIVE` всю жизнь соединения.
  Второй runtime получает отказ, а не аннулирует работу живого процесса.
  WAL/read replicas/multi-writer здесь не вводятся; новая БД использует default journal mode.
  Техническое продолжение на Linux: [pre-SQLite ownership sidecar](../storage-ownership.md)
  устраняет одновременный отказ обоих startup при EXCLUSIVE promotion. SQLite
  locking сохраняется; private runtime directory всё ещё обязан проверять daemon.
- Durable epoch увеличивается в транзакции startup. Все queued/running jobs
  прошлого процесса становятся `outcome_unknown`, группы получают сохраняемые
  блокировки с причиной/ревизией. Даже queued считается неопределённым
  консервативно; автоматического replay нет.
- Запись перехода состояния и её audit event атомарны. До успешного durable
  start dispatch недопустим. При ошибке storage не повторять hardware operation.
  Safe completion требует фактического подтверждения адаптера; поздний success
  не снимает уже записанный `outcome_unknown`.
- Reconciliation PoC: только локальный operator через отдельный Unix socket,
  проверка peer credentials, явное подтверждение конкретной группы/ревизии,
  подтверждённое безопасное завершение mock-адаптера и аудит. Никакого remote
  force-unlock, автоматической разблокировки по TTL/ready или повторов операций.
  Первый storage-срез **не имеет метода unlock и не открывает socket**.
- Application ID/schema version проверяются до инициализации; неизвестная БД,
  будущая схема и изменение topology отклоняются без миграции. При startup
  выполняются quick_check/foreign_key_check. Новая Unix-БД создаётся `0600`,
  права существующих файлов не изменяются. Выбор private runtime directory
  и проверка его защиты — обязанность будущего daemon startup.

## Альтернативы и последствия

`sqlx` допустим по спецификации, но владелец выбрал rusqlite. Несколько соединений
с WAL потребовали бы отдельного надёжного механизма единственности runtime:
просто SQLite write transaction не позволяет отличить рестарт от второго процесса.
Exclusive connection упрощает PoC, но исключает стороннее online-чтение БД;
статус/аудит должны идти через daemon, backup/migrations потребуют отдельного плана.

Первый kernel сохранял только logical membership. Следующий
[lease-срез](../group-leases.md) добавил capability/observation/epoch snapshots,
TTL и current-role policy через GatewayCore. Схема повышена до 2; prototype DB 1
сохраняется, но без отдельной миграции не открывается. Topology changes всё ещё
запрещены. SafetyJournal остаётся низкоуровневым bookkeeping API без authentication
и policy: внешний интерфейс должен идти через GatewayCore. Ни record_started,
ни start_read **не являются переносимым разрешением на actual I/O**.

## Проверка

Техническое продолжение: отдельный OS thread, bounded Tokio mpsc/oneshot,
сериализованный callback с повторным TTL check после commit, settlement до reply,
drain на shutdown и отсутствие replay после worker loss. Это internal mock API,
не новый публичный контракт UART jobs или transport cancellation. Tokio 1.54.1
зафиксирован с sync feature (MSRV metadata 1.85); тестовый runtime/macros — dev features.

[Storage-срез B1](../stage-b1.md): отдельные соединения, competing clients,
process exit, persistent block, чужой job ID, ошибки audit/start/finish/recovery,
foreign DB, SQL parameters, sequence overflow и permissions. Это не доказательство
физического stop, hardware recovery, power-loss durability или полной безопасности релиза.
