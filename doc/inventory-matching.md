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
не проверялись. Связь с core config/worker/public inventory ещё не реализована.
