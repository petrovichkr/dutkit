# Авторизованный mock gateway: HTTP, MCP и CLI

Реализован программный срез B2: реальные `dutkitd serve` и сетевой `dutkit`,
общий credential-bound worker, OpenAPI и официальный rmcp. Это не готовый MVP:
Mock UART logs/exchange jobs и локальный operator socket добавлены следующими
срезами. Физический/timed collector, hardware и lifecycle executor не завершены.

## Запуск

```sh
cargo build --workspace --locked
dutkitd serve --config /absolute/private/lab.toml \
  --credentials /absolute/private/credentials.json \
  --runtime-dir /absolute/private/runtime \
  --mock-fixtures /absolute/private/fixtures.json
dutkit --endpoint http://127.0.0.1:8765 --token-file /absolute/private/token health --output json
```

Daemon принимает только явно выбранные mock fixtures и loopback bind из строгой
конфигурации. Нет discovery `/dev` или real-adapter fallback. `--listen-port 0`
выбирает ephemeral development port; readiness — одна JSON-строка в stderr
`{"event":"ready","address":"127.0.0.1:PORT","backend":"mock"}`. stdout daemon
пуст. SIGTERM/Ctrl+C закрывают HTTP/MCP и дожидаются settlement/SQLite teardown.

Runtime directory должен существовать, принадлежать effective UID и иметь 0700;
его FD удерживается самим worker до закрытия SQLite, включая потерю async-owner.
Не допускаются symlink-компоненты и небезопасные writable ancestors. Требуется
Linux `/proc/self/fd`. Чужие права не исправляются; файлы не удаляются.

Config, credential store, fixtures и клиентский token file читаются как regular
files текущего effective UID с mode 0600, без symlinks/hardlinks, с размерными
ограничениями и descriptor-based чтением. Пример `config/lab.example.toml` остаётся
read-only шаблоном, не готовой private установкой. Содержимое ошибочного файла,
selector, путь и секрет не попадают в сообщения.

## Credentials и текущие права

Строгий JSON credential store версии 1 содержит `credentials` с полями
`credential_id`, `principal`, `role` (`observer` или `tester`) и `sha256`:
lowercase SHA-256 **декодированных 32 bytes** bearer token. Raw bearer передаётся
как 64 lowercase hex characters; клиентский token file допускает один завершающий LF.
Operator role в remote credentials не допускается.

Локальная утилита `dutkitd credentials init/issue/revoke` использует CSPRNG,
private файлы и atomic publication; секрет не печатается. Утилита не открывает
runtime SQLite и не предоставляет remote provisioning endpoint. См.
[credential administration](credential-admin.md) и [quickstart](quickstart.md).

На каждом HTTP request middleware вне Tokio executor безопасно перечитывает
credential store. Валидный неизменившийся snapshot не требует write-lock и не
мешает concurrent admission; изменения применяются атомарно. Удаление, rotation,
смена principal и роли отзывают прежние handles/tickets. Невалидный/unreadable
reload закрывает authority, а не сохраняет старые разрешения. Восстановление
валидного файла создаёт свежие handles; poisoned authority не оживает.

Истечения токенов PoC нет по решению владельца. Отзыв не означает остановку
уже начатой операции; worker перепроверяет authority непосредственно при dispatch.
Нет auth cookie или доверия к owner, MCP metadata, session ID и SSH credentials.

## Поддерживаемая поверхность

- HTTP: `/api/v1/health`, `/api/v1/devices`, `/api/v1/devices/{id}`,
  `/api/v1/leases`, `/api/v1/leases/{id}/renew`, `/api/v1/leases/{id}`,
  `/api/v1/jobs/{id}`, `/api/v1/jobs/{id}/cancel` с методами спецификации.
- Авторизованный OpenAPI 3.1: `/api/v1/openapi.json`.
- MCP `/mcp`: `lab_health`, inventory/get, acquire/renew/release, job status/cancel;
  resources `lab://devices`, `lab://capabilities`, `lab://jobs/{job_id}`.
- CLI: health, devices list/get, lease acquire/renew/release, jobs status/cancel;
  прежний локальный config validate сохранён. `uart logs` и `uart test-exchange`
  используют ту же авторизованную поверхность, см. [logs](uart-logs.md) и
  [exchange](uart-exchange.md). Локальные init/setup --plan/doctor/managed — только
  reviewable topology планы. `managed --apply` меняет только private managed files
  после exact-digest terminal approval; это не OS/service/binary installer.

HTTP/MCP используют общие typed outputs и domain envelopes. Lease показывает
logical group/members и фактический remaining `expires_in_ms`, не выдуманный UTC
deadline. Unknown fields и неверные ID/TTL отвергаются. Payload limit 64 KiB,
concurrency 64, bounded worker mailbox и request deadline. Таймаут/потеря ответа
после возможного mutation admission не разрешает replay; CLI возвращает
OUTCOME_UNKNOWN/exit 8. Proxy, redirects и retries CLI отключены; endpoint —
HTTP loopback base URL без `/api/v1`, userinfo/query/fragment и чужого path.

Host проверяется по exact loopback authority, любой Origin отвергается.
`--allow-host HOST:PORT` явно добавляет согласованный loopback forwarding authority,
не wildcard. Legacy initialize и 2026 discover поддерживаются официальным SDK.
Legacy session ID дополнительно связан с trusted principal на POST/GET/DELETE;
foreign SSE/DELETE и неизвестные sessions не дают доступа. Session bound 64;
owner DELETE освобождает capacity. Auth применяется заново и к каталогу/resources.

## Доказательства и ограничения

Rust tests проверяют реальные router/server и файловую auth, role/revoke/recovery,
strict schemas/OpenAPI, lease scope/deadline и legacy/stateless isolation. Отдельный
CLI process конкурирует с официальным MCP SDK через настоящую сеть и общий core.
Реальные OpenCode 2.2.7 и Codex 0.172.0 проверены через изолированный локальный LLM
fixture без внешнего inference; см. [client acceptance](client-acceptance.md).

Локальный [operator socket](operator-socket.md) проверяет kernel peer UID и
динамическую policy, требует одноразовый exact-plan approval. Нет remote unlock.
UART privacy/truncation подключены к общей поверхности; сбор пока только от
явного одноразового mock-источника, не физический/timed collector.
Протоколы [SSH-тестов](topology-acceptance.md) отдельно фиксируют фактически
проверенные сценарии. Нет hardware, target VM/systemd/udev, ARM или полного
coverage/security-audit доказательства. Локальный PoC не означает полный MVP.

Runtime schema теперь 3: persistent exchange keys сохраняются при restart.
Prototype schema 2 отвергается без миграции и без изменения данных. Не удалять
и не заменять старую БД для обхода ошибки; для намеренно нового mock-сеанса можно
явно выбрать другой private runtime directory, сохранив прежний для осмотра.
