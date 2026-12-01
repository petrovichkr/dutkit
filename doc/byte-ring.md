# Механика ограниченного byte ring

Независимая внутренняя основа C, не готовый UART logs endpoint. `ByteRing` хранит
от 1 байта до 1 MiB в фиксированном allocation. Append сохраняет newest suffix,
не копируя отброшенный prefix; read ограничен `ReadLimit` (1–8192 байт).
Последовательность абсолютная, checked; overflow атомарно отвергает append без
изменения прежних данных и без wrap/reuse sequence.

Opaque cursor связан с экземпляром и explicit reset scope. Cursor не credential,
не сериализуется и не является выбранным public UART token. Перезаписанный offset
даёт bounded bytes с `truncated`; foreign/reset cursor отвергается. Reset очищает
доступную retention и меняет scope, но не перематывает sequence. Это не гарантия
secure memory erasure. Debug не содержит bytes, результат помечен как untrusted.
UTF-8 намеренно не декодируется; codepoint может быть разделён между chunks.

Кольцо **не подключено** к worker fixture read или физическому порту. Нет collector,
policy, lease ownership, сбора без lease, автоматической очистки при смене owner
или public restart epoch. Эти решения требуют [согласования](open-contracts.md).

Тесты проверяют границы, wrap/overwrite, oversized append, cursor scopes/reset,
бинарные bytes/UTF-8 chunks и sequence exhaustion. Дополнительный Linux PTY-тест
выделяет только новую виртуальную пару через safe `rustix` APIs, включает raw mode
на ней, передаёт binary/UTF-8/недоверенную строку и проверяет bounded retention.
Ожидание ограничено poll timeout, sleep/replay нет. `rustix 1.1.6` — pinned
dev-dependency; Python/serialport и собственный unsafe код для PTY не нужны.

Это PTY-fed ring test, **не тест production UART adapter**, DTR/RTS, cancellation,
physical unplug или kernel/udev на целевой ОС. C и локальный PoC не завершены.
