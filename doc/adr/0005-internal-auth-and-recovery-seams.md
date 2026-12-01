# ADR 0005: внутренние границы авторизации и mock recovery

Статус: **предложено для дальнейшего продукта**; ниже описаны реализуемые
обратимые внутренние решения, не согласование публичных контрактов владельцем.
Дата: 2026-12-02.

## Контекст

Основа групп/SQLite/reconciliation принята в ADR 0001/0003. Однако provisioning,
отзыв сетевых credentials, operator UID/socket и UART privacy пока не согласованы.
Нельзя выпускать transport, доверяющий owner/role из запроса, или превращать
неопределённость в ready по timeout. Владелец разрешил временные внутренние
интерфейсы для независимой разработки.

## Техническое решение внутреннего среза

- Разделить доверенный `MockClient` с asserted AccessContext и привязанный к
  opaque process-local credential `AuthenticatedClient`. Будущим handlers
  передавать только второй, никогда authority/control или journal.
- Фиксировать authority при старте worker, а не выбирать из клиентского запроса.
  Ticket проверяется при admission и заново в сериализованном turn. Смена роли
  увеличивает generation и аннулирует queued tickets; отзыв удаляет credential.
- Удерживать authority read-lock на bounded synchronous mock turn; admission
  использует shared try_read, не блокируя executor и не мешая обычной конкуренции.
  Mutation требует exclusive write-lock; reader panic явно отравляет authority.
  Это простая mock-основа, не модель долгого I/O.
  Управляющие mutation calls требуют blocking/local orchestration.
- Reconciliation plan связан с runtime scope, epoch и immutable block revision.
  Journal atomically CAS-удаляет блокировку вместе с audit, не переписывая unknown
  result. Active jobs любой интерфейсной части группы запрещают применение.
- Только локальный MockControl создаёт stop evidence после all-member inspection
  в одном worker turn. Он принимает trusted assertion оператора, но пока не
  реализует peer authorization, socket или интерактивное подтверждение.
- Не менять prototype schema 2 в этом срезе. Existing recovery audit содержит
  principal/approval request/group/job, но отдельное хранение применённой revision
  остаётся задачей operator/storage-среза. Полная процедура ещё не завершена.

## Альтернативы и последствия

Снимок роли при HTTP admission недостаточен: во время очереди credential может
быть отозван. Внешний owner или session ID не источник authority. Универсальный
remote unlock, boolean safe_stop из запроса, automatic replay и разблокировка
по TTL отвергнуты принятой архитектурой.

Публичный bearer/file/OAuth контракт этим ADR не выбирается. Форма локальных
handles намеренно не сериализуется. Для production transport нужно согласование
credentials и проверка целевых клиентов; для operator socket — Unix peer contract
и подтверждение ревизии; для UART — collection/privacy/epoch semantics. Решение
об удержании lock требует пересмотра перед долгими или асинхронными адаптерами.

## Проверки

См. [актуальность авторизации](../internal-authentication.md) и
[mock reconciliation](../mock-reconciliation.md). Тесты должны подтверждать
queued revocation/downgrade без job/I/O, cross-authority rejection, poison,
nonblocking admission, stale/replayed plans, active sibling jobs и audit rollback.
Эти тесты не являются приёмкой credentials provisioning или physical safe stop.
