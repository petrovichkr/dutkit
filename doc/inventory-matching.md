# Детерминированное сопоставление USB inventory

Независимая software-only основа этапа D:
[`dutkit_hardware::inventory`](../crates/dutkit-hardware/src/inventory.rs).
Вход — только явно переданные синтетические snapshots. Модуль не читает
`/dev`, sysfs, udev, environment или сеть, не запускает команды и не меняет службы.
Это **не discovery adapter, udev driver, debug-service health check или аппаратная
валидация**; этап D целиком не завершён.

## Контракт локального адаптера

- `UsbSelector::new(kind, vid, pid)` требует ровно четыре ASCII hex-цифры для
  каждого ID; регистр нормализуется числовым представлением. Виды `Usb`,
  `UsbUart`, `UsbDebug` сопоставляются строго, без автоматического расширения.
- Явные необязательные `serial`, `interface`, `port_number`, физический `id_path`
  должны совпадать точно. Отсутствующее поле selector — wildcard, но отсутствующее
  наблюдаемое поле не удовлетворяет явно заданному значению. Наследования полей
  от родителя/соседнего интерфейса нет.
- `SnapshotRecord::new(identity_path, observed)` принимает уникальный путь
  **конечного интерфейса**, отдельно от общего родительского ID_PATH. Путь
  синтаксически абсолютный, без пустых компонентов, `.` и `..`. Это не проверка
  файловой системы: будущий trusted collector обязан сам разрешать aliases.
- `Snapshot::new(records)` отклоняет повторный endpoint path даже с разными
  descriptors. Общий ID_PATH допустим: несколько USB–UART портов могут иметь
  одинаковые VID/PID, serial, interface и ID_PATH, различаясь `port_number`.
- `match_selector` возвращает `Offline`, `Unique(OpaqueHandle)` или ошибку
  `Ambiguous`. Никогда не выбирает первое совпадение. Порядок записей не влияет
  на неоднозначность и identity выбранного устройства.
- `OpaqueHandle` заимствует ровно один immutable snapshot; его индекс — только
  process-local позиция, не identity, credential или передаваемый удалённо handle.
  `Unique` означает единственное наблюдение, **не ready/доступ/activation**.

Это статические, явно утверждённые оператором selectors, не разрешение
автоматически обнаруживать или активировать аппаратуру. Модуль не назначает
physical resource groups, не выдаёт leases и не обходит policy.

## Ограничения и приватность

Не более 1024 записей; serial — до 256 UTF-8 bytes; endpoint path и ID_PATH — до
512 bytes каждый. Пустые строки, управляющие символы и внешние пробелы запрещены.
Interface — `u8`, port number — `u16`. Конструкторы и consuming builders валидируют
вход до сохранения копии; поля приватны. Ошибки не содержат исходных значений;
`Debug` всех identity-bearing типов редактирован. Нет serde/transport DTO и новых
dependencies, в частности зависимости hardware → core.

`CanonicalIdentity` — bounded canonical source для будущего **локального** bridge
к существующим core observations. Включает kind, нормализованные VID/PID, endpoint
path и все наблюдаемые optional fields; length-delimited encoding различает
отсутствие поля и коллизии разделителей. Размер ограничен входными полями
(менее 2 KiB). Это не криптографический fingerprint или глобальный scope.
`as_local_str()` намеренно возвращает чувствительный материал только внутреннему
адаптеру: его нельзя логировать, сериализовать или отдавать HTTP/MCP/CLI.

Generation/availability остаются ответственностью существующего core. Unplug
передаётся отдельным offline observation; replug с прежними descriptors даёт тот
же canonical source, **не** разрешение восстановить прежнюю lease или скрыть
промежуточный offline. Изменение любого наблюдаемого поля меняет source. Проверки
непосредственно перед I/O, неизвестный outcome и recovery не реализуются заново.

## Локальный bridge к утверждённому каталогу

[`dutkitd::inventory::match_catalog`](../crates/dutkitd/src/inventory.rs) — чистый
локальный binding/review plan, не новый transport contract. Принимает immutable
`DeviceCatalog` и явно переданный `Snapshot`, возвращает только известные logical
IDs и `Offline`, `Unique(MatchedEndpoint)` либо `Ambiguous`. Новые наблюдения не
добавляют устройства, группы или capabilities; catalog не изменяется. Результат
не сериализуется, не клонируется и заимствует snapshot, не выдавая lifetime-free
handle. `Debug` скрывает serial, пути, canonical source и comparison digest.

Используются только существующие selectors, без расширения TOML/schema:

- `Usb`: точные VID/PID/serial и строго kind `Usb`. Совпадение нескольких ports
  остаётся неоднозначным: существующая конфигурация не умеет уточнить port.
- `DebugProbe`: точный serial и kind `UsbDebug` среди **всех** VID/PID; одинаковый
  serial нескольких endpoints не разрешается выбором первого.
- `Uart`: точный `by_id` и kind `UsbUart` по caller-supplied `identity_path`.
  Это не поиск symlink target: caller обязан согласованно представить alias
  утверждённого by-id endpoint. Путь `/dev/ttyUSB…` сам по себе не совпадёт с
  `/dev/serial/by-id/…`. Host canonicalization, sysfs/udev и чтения `/dev` нет.
- Новые pure queries `match_serial` и `match_endpoint_path` используют тот же
  unique-match helper, не раскрывая список raw records. Selector, который нельзя
  представить валидным observation, остаётся offline, без изменения core schema.
- Защитная проверка нескольких claims одного snapshot record переводит **все**
  такие claims в `Ambiguous`. Текущая строгая конфигурация уже исключает одинаковые
  same-kind selectors; duplicate paths разных kinds отклоняются самим snapshot.
  Группировка физических плат по descriptors не угадывается.

`MatchedEndpoint::local_comparison_identity()` вычисляет domain-separated SHA-256
от полного canonical source и возвращает redacted `DeviceIdentity` фиксированного
размера (prefix + 64 hex digits). Это устраняет несовместимость пределов source
и core identity (1024 bytes), но **не** вводит глобальный публичный identifier,
credential или гарантию непрерывности между snapshots. Raw source остаётся
доступен только через чувствительную локальную границу handle. Digest также
нельзя публиковать. Отдельный offline между unplug/replug нельзя пропускать.

`Unique` означает **matched, не ready**. Bridge не создаёт adapters, не строит
`ObservationState::Ready`, не вызывает GatewayCore/worker, не меняет observations,
leases, jobs, authorization или SQLite. Реальные discovery, explicit readiness
observation и проверка непосредственно перед I/O остаются отдельной работой.

## Проверки и границы доказательства

[`tests/inventory.rs`](../crates/dutkit-hardware/tests/inventory.rs) проверяет
неоднозначный serial, shared-parent multiport, точное сопоставление всех полей,
неполные descriptors, USB/debug variants, duplicate paths в обоих порядках,
synthetic unplug/replug/replacement, bounds, redaction и canonical encoding.

- RED: `cargo test -p dutkit-hardware --test inventory --locked` → ожидаемый
  `E0432`, отсутствующий модуль `dutkit_hardware::inventory`; tests-only checkpoint
  `69aa03d`.
- GREEN: та же команда → 10 passed; `cargo test -p dutkit-hardware --locked`
  → 25 tests passed, включая существующие mock/buffer/virtual PTY tests.
- `cargo clippy -p dutkit-hardware --all-targets --locked -- -D warnings` → PASS.

Полный repository gate и Docker acceptance выполняются интегрирующей сессией.
Coverage percentage не измерялся. Реальная стабильность descriptors, kernel/udev,
USB hotplug, permission checks и утверждённое физическое оборудование здесь
не проверялись. Связь с worker/public inventory ещё не реализована.

Проверки software-only bridge (journey: trusted local adapter сопоставляет только
утверждённый каталог, без activation или расширения policy):

- RED checkpoint `22b1343`: `cargo test -p dutkitd --test inventory --locked`
  → ожидаемый `E0432`, отсутствующий модуль `dutkitd::inventory`.
- Та же команда после реализации → **8 passed**: offline, debug ambiguity во
  всех VID/PID и обоих порядках, multiport UART, USB kind/VID/PID/serial,
  unplug/replacement digest, unchanged membership/capabilities и redaction.
- `cargo test -p dutkit-hardware --test inventory_bridge --locked` → **3 passed**:
  pure queries, aliases/kind, duplicate/noncanonical paths.
- `cargo test -p dutkitd --lib inventory --locked` → **1 passed**: все конфликтующие
  claims отклонены, независимый endpoint сохранён.
- `cargo test -p dutkitd --doc --locked` → **1 passed**, compile-fail lifetime proof.
- `cargo test -p dutkit-hardware --locked` → **29 passed**.
- `cargo clippy -p dutkitd --test inventory --locked -- -D warnings` и
  `cargo clippy -p dutkit-hardware --all-targets --locked -- -D warnings` → PASS.
- `cargo clippy -p dutkitd --all-targets --locked -- -D warnings` → PASS после
  устранения временного compile blocker в параллельной collector-ветке работы.

Coverage percentage для bridge не измерялся. Repository gate запускался, но на
момент проверки остановился на форматировании параллельно изменяемых CLI/worker
файлов вне этого среза; окончательный полный gate выполняет интегрирующая сессия.
HTTP/MCP DTO не менялись. Этап D целиком и аппаратная готовность не заявляются.
