# План разработки

Состояние: реализован первый независимый срез A — workspace, строгая конфигурация,
входные DTO/коды ошибок, role/capability policy, mock и часы. Рабочего сервиса нет;
ни один этап целиком пока не принят. См. [срез A](stage-a.md).
Продолжение A: явные группы конфигурации, immutable catalog и process-local
наблюдения identity/availability/generation; это ещё не leases/registry/recovery B1.
Начат B1: SQLite safety journal/jobs/audit, сохраняемые recovery-блокировки,
group leases/TTL, snapshots и policy/lease checks, serialized mock worker/read.
HTTP/MCP/CLI, реальное оборудование и локальное reconciliation впереди.
См. [срез B1](stage-b1.md), [leases](group-leases.md), [worker](mock-worker.md).

## Решения до этапа A

- [x] Выбрать GitHub owner, видимость и лицензию: `petrovichkr`, public, Apache-2.0.
- [x] Выбрать имена: **DutKit**, `petrovichkr/dutkit`, CLI `dutkit`, daemon `dutkitd`.
- [x] Согласовать основу [ADR 0001](adr/0001-resource-model.md): групповые аренды,
  fail-closed recovery; процедура локального reconciliation согласована в ADR 0003,
  но пока не реализована.
- [x] PoC = один gateway и несколько клиентов; федерация вне PoC.
- [ ] Определить модель аутентификации, provisioning/revocation credentials,
  поддерживаемые MCP-клиенты и их версии. Выбрать `rmcp` после compatibility spike.
- [x] Выбрать SQLite: rusqlite с bundled SQLite, см. [ADR 0003](adr/0003-sqlite-safety-journal.md).
- [ ] Выбрать поддерживаемые Linux ОС. Для среза A зафиксирован Rust 1.88.0 /
  MSRV 1.88; см. [ADR 0002](adr/0002-stage-a-baseline.md).
- [ ] Уточнить создание jobs: `uart_test_exchange` синхронный или возвращает job?
  Нужны semantics повторного request после потери ответа и idempotency key.
- [x] Согласовать локальное operator reconciliation для PoC: peer credentials,
  конкретная группа/ревизия, подтверждение safe stop mock и оператора, audit;
  **процедура ещё не реализована**, см. ADR 0003.
- [ ] Уточнить UART read: сбор во время отсутствия lease, курсор после рестарта,
  очистка/доступ к логам предыдущего владельца, действие открытия порта на DTR/RTS.
- [ ] Уточнить rollback миграций БД и источник доверия релизов для upgrade.

## Порядок реализации

| Этап | Результат | Проверка окончания |
|---|---|---|
| A | Workspace из пяти crates, конфигурация/DTO, policy, mock, clock abstraction; lockfile/toolchain | Строгая валидация, policy и mock tests; fmt/clippy/test в CI |
| B1 | Registry, SQLite leases/jobs/audit, groups, recovery | Конкуренция, чужая lease, TTL, рестарт, неуспешный cleanup |
| B2 | Авторизованные HTTP API + OpenAPI, CLI и rmcp tools/resources | Одинаковые результаты/ошибки; сквозной конфликт acquire CLI ↔ MCP |
| C | UART ring buffer/cursors и фиксированные test profiles | PTY: binary/UTF-8, truncation, timeout, cancellation; затем согласованная плата |
| D | USB inventory, debug status, identity checks | Ambiguous match, unplug/replug, многопортовый USB–UART; утверждённые устройства |
| E | init/discover/setup/doctor/connect/status/logs, systemd/SSH templates | Чистая VM, повторный setup, SSH/MCP/CLI end-to-end, отсутствие TTY в обычных командах |
| E2 | Manifest, upgrade/uninstall, backup/rollback | Внешние изменения выявляются, чужие файлы сохраняются, отказ от подтверждения не меняет систему |
| F | Прошивка/питание/USB-IP и operator approval | Отдельный согласованный набор hardware-приёмок |

B2 на mock — первый сквозной демонстрационный срез, **не завершённый MVP**:
Definition of Done исходной спеки требует A–E2 с явно учтёнными hardware blockers.

## Проверки и публикация

Публикация отложена до завершения **PoC**, а не полного MVP. До этого не создавать
GitHub-репозиторий и не выполнять push. Владелец согласовал локальный mock-only
PoC 2026-12-01: [границы и критерии](poc.md). B2 и ограниченный mock UART-срез C
составляют его основу; реальные платы, SSH-развёртывание и lifecycle вне приёмки PoC.
Перед публикацией привести README и документацию в соответствие с фактически
проверенными возможностями PoC; предлагаемые ADR не выдавать за принятые решения.

После появления workspace обязательны:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo build --workspace --release --locked
```

Отдельно проверять сборку Linux x86_64/aarch64; cross-build не считать
подтверждением аппаратной работоспособности. Протокол приёмки должен фиксировать
коммит, ОС/архитектуру, версии клиентов, команды, результаты и пропущенные сценарии.
До реализации запуск этих команд не является проверкой текущего репозитория.

Целевой публичный репозиторий: `https://github.com/petrovichkr/dutkit`.
Лицензия: Apache-2.0; локальные агентские инструкции находятся в `AGENTS.md`
и `.agents/`. Фактическое состояние публикации проверяется через Git remote
и GitHub, а не по отметке этапа разработки.
