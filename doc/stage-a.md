# Первый срез A

Реализован фундамент, **не завершён этап A или PoC**. Бинарники `dutkit`/`dutkitd`
пока печатают диагностическое сообщение в stderr и завершаются с кодом 1;
порты, устройства и SQLite не открывают. CLI-команд и daemon runtime ещё нет.

## Что проверяется сейчас

- Пять crates, Rust 1.88.0, edition 2024, pinned dependencies и Cargo.lock.
- `dutkit-protocol`: строгие acquire/read DTO, IDs и TTL/read bounds, коды ошибок.
  Owner/client_id не принимаются; транспортный response envelope пока не реализован.
- `dutkit-core`: read-only YAML parser для примера §5, unknown/duplicate fields,
  IDs/selectors, kind/capabilities и лимиты; loopback bind; безопасные сообщения
  ошибок без содержимого конфига. Одинаковые selector отвергаются, но сопоставление
  физических интерфейсов/групп и разрешение symlink/udev пока не реализованы.
- Role/action/kind/capability policy; не заменяет authentication, lease или identity.
- Monotonic clock и ручные часы с проверкой overflow, без sleep в тестах.
- Детерминированный mock fixture read, binary bytes, bounded read, identity change,
  offline/timeout/outcome_unknown injection и счётчик попыток без retry.
  Это не UART collector, ring buffer, profile executor или cursor API.

Пример [config/lab.example.yaml](../config/lab.example.yaml) проверяется тестом,
но не разрешает доступ к реальным устройствам и не задаёт полный runtime.

## Команды проверки

```sh
python3 .agents/scripts/check.py
python3 -B -m unittest discover -s .agents/scripts -p 'test_*.py'
cargo build --workspace --release --locked
```

Gate уже содержал fmt/Clippy/locked tests; после появления workspace эти проверки
обязательны. CI теперь имеет native x86_64/aarch64 jobs и release build.
Локальные результаты и ограничения записаны в
[handoff](../.agents/handoffs/0002-stage-a-foundation.md).
На Linux x86_64 / Rust 1.88.0: gate (fmt/Clippy/19 Rust tests), 4 теста самого
gate и release build прошли. Smoke проверка обоих release stubs подтвердила
exit 1, пустой stdout и явную диагностику в stderr. CI ещё не запускался.

## TDD evidence

Сценарии выведены из §5–6, §9, §11 спецификации и bootstrap handoff.
Сначала добавлены workspace/test targets, затем `cargo test --workspace` дал
compile-time RED: E0432 для отсутствующих AcquireRequest/ErrorCode/ReadLogsRequest
и Adapter/MockAdapter/MockFault. После реализации те же targets прошли;
добавлены дополнительные негативные и matrix tests.
Коммиты RED/GREEN не создавались: разрешения на commit в текущей сессии не было.

| Гарантия | Test target | Вид |
|---|---|---|
| DTO bounds, strict fields, IDs и safe error codes | `crates/dutkit-protocol/tests/contract.rs` | Integration |
| Strict config, known IDs, selector duplicates, example, safe errors | `crates/dutkit-core/tests/foundation.rs` | Integration |
| Role/action/kind/capability matrix и fake/monotonic clocks | `crates/dutkit-core/tests/foundation.rs` | Integration |
| Binary bounded fixture, injected failures, identity, no retry | `crates/dutkit-hardware/tests/mock.rs` | Integration |

Процент покрытия не измерен: `cargo llvm-cov --version` сообщил, что команда
не установлена. Нельзя считать 80% coverage доказанными. End-to-end, concurrency,
recovery, PTY, аппаратные, SSH и реальные MCP-client tests относятся к следующим срезам.
