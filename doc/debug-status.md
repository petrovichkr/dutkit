# Debug status: явный mock-срез

Реализован read-only software-срез этапа D по §6 [спецификации](dutkit-spec.md):

- HTTP: `GET /api/v1/devices/{id}/debug-status`;
- MCP: `debug_status` с единственным параметром `device_id`;
- CLI: `dutkit debug status DEVICE` (обычные защищённые credentials);
- внутренний SDK: credential-bound `AuthenticatedClient::debug_status`.

Все интерфейсы вызывают один worker/core path. Core отдельно проверяет
`Action::DebugStatus`, kind `debug_probe` и configured capability `status`;
inventory permission не заменяет эти проверки. Observer может читать статус,
но это не даёт аренду, управление сервисом или доступ к памяти. Credentials
проверяются при admission и заново на worker при dispatch. Статус не создаёт
lease/job и не открывает физическое устройство.

## Безопасная проекция

Пример `data` внутри обычного `ApiResponse`:

```json
{
  "device_id": "bench-probe-01",
  "probe_availability": "ready",
  "service_state": "not_configured",
  "backend": "mock"
}
```

`probe_availability`: `offline`, `ready`, `faulted` — свежее synthetic observation.
`service_state`: `not_configured`, `unknown`, `stopped`, `running`.
Поле `backend` строго типизировано: только `mock`. DTO не допускает неизвестных
полей. Нет host/port/PID/path/profile command/raw serial, TCP readiness или
утверждения о здоровье OpenOCD. `ready` относится только к mock-зонду, не сервису.

Без явной конфигурации сервиса ответ — `not_configured`, даже при ready-зонде.
При offline/faulted-зонде настроенный mock-сервис проецируется как `unknown`,
а не stale `running`. При смене synthetic identity прежнее service observation
также становится `unknown` до нового явного локального задания состояния.
Возврат того же identity после synthetic offline сохраняет явно заданный fixture.
Неизвестный device ID даёт `NOT_FOUND`; другой kind или отсутствие capability —
`FORBIDDEN`; отозванный credential — `UNAUTHORIZED`. Offline/faulted здесь —
успешная read-only проекция состояния, не попытка обращения к устройству.

## Явные fixtures и границы

В закрытом startup JSON для `debug_probe` разрешено необязательное поле:

```json
{
  "device_id": "bench-probe-01",
  "identity": "synthetic-probe",
  "bytes": [],
  "debug_service": { "running": false }
}
```

Отсутствующее поле или `null` означает `not_configured`; boolean `running`
обязателен внутри записи. Неизвестные поля и неверный тип отвергаются.
Такая запись у UART/USB недопустима. Ошибка fixtures возникает до открытия БД;
ничего не создаётся в runtime. Trusted local `MockControl::set_debug_service`
меняет только synthetic state; он не передаётся HTTP/MCP handlers.

Это не OpenOCD/vendor service adapter: нет subprocess, discovery, sysfs, TCP
пробы debug-сервиса, JTAG/SWD или чтения памяти. Реальный adapter, lifecycle
сервиса и аппаратная приёмка требуют отдельно утверждённого host/operation.
Срез не означает завершение или аппаратную приёмку D.

## TDD и проверки

User journey: Observer получает безопасное различие presence/service state без
управления оборудованием; все transports показывают одинаковый результат.

- RED checkpoint `3e8affd`: `cargo test -p dutkitd --test debug_status --locked`
  завершился ошибкой компиляции: отсутствовали `AuthenticatedClient::debug_status`,
  `MockDebugService` и `DebugServiceState`.
- GREEN: `cargo test -p dutkit --test debug_gateway -p dutkitd --test debug_status
  -p dutkit-protocol --test debug_status --locked`: 6 tests PASS. Protocol strict
  backend/enums/fields; Observer/capability/kind/not-found/revocation; explicit
  running/stopped/offline/fault/identity; startup invalid fixtures до БД; actual
  disposable mock gateway + CLI + официальный MCP SDK + HTTP одинаковая проекция,
  strict params/Host/auth и нулевые adapter attempts.
- Интегрированное дерево: `cargo test --workspace --locked` — 343 Rust tests
  PASS; `cargo clippy --workspace --all-targets --locked -- -D warnings` — PASS.
  Это native software/mock evidence, не проверка оборудования.
- Интеграционный тест поднимает только временный loopback mock gateway, не
  обращается к debug-сервисам или физическим устройствам. Аппаратные тесты и
  coverage instrumentation не запускались; процент покрытия не заявляется.
