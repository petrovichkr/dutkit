# Приёмка настоящих MCP-клиентов

После обновления клиента **OpenCode 2.4.3** и **Codex 0.172.0** прошли
`--cross-lease --timed-source` с release `bea29309…` / `7f16cf74…`.
Использованы профили из `dutkit connect`; подтверждены timed mock UART,
изоляция cursor между арендами и общий idempotency key.
Отчёт: `/tmp/opencode/dutkit-clients-v8kem26b/report.json`.

## Актуальное продолжение: native profile proposals

Последний расширенный release run: **PASS** с профилями из настоящего `connect`,
а не независимо написанной MCP-конфигурацией runner. OpenCode **2.2.7** и Codex
**0.172.0** выполнили inventory/debug/UART/exchange; общий job key, конфликт
физической группы и успешный successor после release подтверждены.
Report: `/tmp/opencode/dutkit-clients-fkvi9ib4/report.json`.
SHA-256 `dutkit`: `d6322508824cbfce02edaaa419c9b2951342a871e9d63983c5e6ae0829b9a6bc`;
`dutkitd`: `001b89d57ddbc91b18a292714717d83223bc4a9bc47485a404dc66c5cfc71a71`.
Python client guards: **16 PASS**. Профили содержат только env reference, не bearer;
исправление over-redaction сохраняет строго один literal placeholder, но не
настоящие credentials или suffixed lookalikes. См. [diagnostics](gateway-diagnostics.md).
Отдельный release PoC с timed source/renew/privacy, connect/status/gateway doctor,
provision/revoke/restart — **PASS**, `/tmp/opencode/dutkit-poc-30kzsub1/report.json`.
Ни hardware, ни guest systemd этим не проверяются. Следующий раздел — исторический
опубликованный baseline, а не идентификаторы нынешних binaries.

Дополнительный hardware-free срез C: `--cross-lease --timed-source` включает
фиксированный источник `mock-uart-ticks-v1`. Реальные OpenCode/Codex получают
растущую binary history под одной lease; проверяются ограничение 4096 bytes,
`untrusted`, точные ticks и отказ от старого cursor у successor. Никакой physical
UART или произвольный source plugin не включается. **PASS** на тех же binaries:
`/tmp/opencode/dutkit-clients-tcq09x6t/report.json`; **17 Python guards PASS**.
```sh
python3 -B tests/clients/run.py --dutkitd target/release/dutkitd \
  --dutkit target/release/dutkit --cross-lease --timed-source
```

## Итоговая release-проверка, 2026-12-02

`python3 -B tests/clients/run.py --dutkitd target/release/dutkitd --dutkit target/release/dutkit --cross-lease`:
**PASS**, реальные OpenCode **2.2.7** и Codex **0.172.0**. Оба клиента выполнили
health, inventory, explicit mock debug status, binary lease-private UART logs и
exchange. Один principal/idempotency key вернул одну job без повторного обмена.
OpenCode MCP acquire → CLI другого principal/интерфейса получил `BUSY`; после
release CLI успешно получил и освободил lease.

Report: `/tmp/opencode/dutkit-clients-sozio33b/report.json`.
SHA-256 `dutkit`: `d11c882125e068fb04558733699260095a017b668904b2b9b92ebb5248c1378c`;
`dutkitd`: `234b16350c30c9b78384861d7c1b805fbe23ba32a5ecb6c6b264f67cf44d1e16`.
Отдельный actual-binary PoC smoke **PASS**, включая provision/revoke/restart/privacy:
`/tmp/opencode/dutkit-poc-05mkee0t/report.json`. Python client fixture regressions:
**15 PASS**, включая exact tool arguments в Responses fixture.
Локальный deterministic inference fixture не заменяет настоящий MCP transport;
это не приёмка качества внешней модели, оборудования или host installer.

## Предварительные условия и запуск

Нужны **уже собранный продуктовый** `dutkitd`, Python 3.11+, Linux с разрешёнными
user/network namespaces, `bwrap`, OpenCode **2.2.7** и Codex CLI **0.172.0**.
Runner ничего не компилирует, не устанавливает и не запускает managed service.
Проверка настоящих MCP catalog/tool invocation:

```sh
python3 -B tests/clients/run.py --dutkitd target/debug/dutkitd
```

Можно выбрать `--client opencode` или `--client codex`. Успех возвращает exit 0
и JSON-отчёт. Любая ошибка, отсутствие sandbox, timeout или недоказанный результат
дают ненулевой exit; fallback к настоящему LLM отсутствует. Необходимо наличие
исполняемых файлов в `/usr/bin` и пакета Codex в `/opt/openai-codex` на этом хосте.

Отдельный расширенный сценарий после успешного health (требуется уже собранный CLI):

```sh
python3 -B tests/clients/run.py --dutkitd target/debug/dutkitd --dutkit target/debug/dutkit --cross-lease
```

Он сначала выполняет client health, затем настоящий OpenCode MCP `lab_acquire`
для Alice/UART и настоящий `dutkit lease acquire` для Bob/debug probe той же
группы `bench-board-01`. Требуются CLI exit **4** и `error.code: BUSY`; после
освобождения lease через CLI Alice, CLI Bob обязан успешно получить и освободить
аренду. Проверяются разные principals и разные интерфейсы одной платы, а не
конкуренция одного logical ID. Действия только mock; повторов side effects нет.

Расширенный сценарий также выполняет inventory/debug/UART/exchange обоими
клиентами; read-only job status можно опрашивать до bounded deadline, exchange
submission при потере ответа автоматически не повторяется.

Ожидаемый интерфейс daemon:

```text
dutkitd serve --config PATH --credentials PATH --runtime-dir PATH --mock-fixtures PATH --listen-port 0
```

Daemon обязан слушать loopback и вывести отдельной строкой в **stderr**:
`{"event":"ready","address":"127.0.0.1:PORT"}`. Runner читает readiness из pipe
с дедлайном 15 секунд, без polling файлов и без повторного запуска. Endpoint —
`http://127.0.0.1:PORT/mcp`, transport — Streamable HTTP официального `rmcp`.
Нужно поддержать classic MCP initialize: OpenCode настроен на `protocol: "legacy"`
(ревизии до 2025-11-25), а не требовать MCP 2026-07-28. Фактическая согласованная
ревизия требует отдельного серверного доказательства; значение config само по себе
её не доказывает. Codex использует свой настоящий HTTP MCP-клиент без адаптера.

## Изоляция и credentials

Каждый запуск создаёт собственный каталог `/tmp/opencode/dutkit-clients-*` (0700).
В отдельном bubblewrap mount/PID/network namespace доступны read-only исходники,
системные executables и только этот writable каталог. Настоящие HOME,
`/etc/opencode`, `/etc/codex`, пользовательские credentials/configs, SSH-agent,
managed OpenCode socket и физические устройства не передаются. `/dev` — sandbox
минимум, а не bind настоящих UART/USB. Сеть отдельная, только loopback: даже
фоновые проверки обновлений/каталогов клиента не могут выйти к провайдеру.

Внутри runner заново задаёт `HOME`, `CODEX_HOME`, `XDG_CONFIG_HOME`, `XDG_DATA_HOME`,
`XDG_STATE_HOME`, `XDG_CACHE_HOME`, `XDG_RUNTIME_DIR`. Окружение строится по allowlist,
не копируется из пользовательского. OpenCode использует `run --standalone`;
`service set/restart/stop` не вызываются. Его config расположен только в private
`XDG_CONFIG_HOME/opencode/opencode.json`, а не в пользовательском global config.

Runner генерирует случайный 32-byte bearer; нижний hex сохраняется в файле 0600.
Credentials JSON v1 содержит только SHA-256 **декодированных bytes**, personal
principal `alice` и роль `tester` (для cross-lease также независимый `bob`). Config, mock fixtures, credentials и журналы
имеют 0600; runtime-каталог — 0700. В аргументах процессов bearer не передаётся:
OpenCode использует `{env:DUTKIT_ACCEPTANCE_TOKEN}`, Codex — `bearer_token_env_var`.
Сохранённые stdout/stderr редактируются, включая синтетический provider key.
Не публиковать private artifacts целиком: внутри остаются случайный bearer,
runtime DB и внутренние клиентские файлы, которые нельзя считать санитизированными.
Удалять можно только конкретный каталог этого запуска, не чужие сессии/кэши.

Mock fixtures schema 1 содержит три logical ID из
[`config/lab.example.toml`](../config/lab.example.toml), синтетические identity
и пустые bytes. Пример конфигурации не разрешает открывать реальные selectors.

## Что проверяет runner

1. Запускает именно переданный продуктовый daemon, не transport spike.
2. Настоящий client строит model-visible MCP catalog. Локальный детерминированный
   inference fixture выбирает из него `lab_health`, не выдумывает название.
   OpenCode имеет `codemode: false`; Codex allowlist ограничен `lab_health` и только
   этот tool имеет явный `approval_mode: approve` при `approval_policy: never`.
3. Fixture возвращает нативный tool call `{}`. Настоящий client выполняет MCP call
   через product daemon, затем отправляет результат обратно локальному fixture.
4. PASS требует в **tool output**, не в тексте assistant, envelope с `ok: true`,
   `request_id`, `data`, а также native completed MCP tool event с **тем же**
   envelope. Exit 0 клиента или слова «успешно» недостаточно.

В OpenCode 2.2.7 management-only `api get /api/mcp` и `mcp list` на свежем private
server возвращали пустой runtime catalog до инициализации agent session, хотя
`api get /api/config` подтверждал config. Поэтому runner проверяет настоящий
model-visible catalog **в invocation path**, а не этот преждевременный status.
`catalog.json` и `fixture.json` сохраняют наблюдаемые имена tools и tool results
без prompt/headers. Native tool-completed events находятся в `invocation.stdout`.

Fixture реализует только локальные OpenAI-compatible Chat Completions SSE
(OpenCode) и Responses SSE (Codex, включая namespace `mcp__dutkit`). Он не реализует MCP JSON-RPC и не заменяет
`rmcp`. Никаких реальных provider credentials, моделей или платных запросов нет.
Это детерминированная проверка client/server integration, не оценка интеллекта LLM.
Вызовов inference максимум шесть на клиент, каждой CLI — 60 секунд,
всего runner — 210 секунд (300 с cross-lease; CLI-запросы имеют deadline 10 с).
Cleanup завершает только созданные process groups;
PID namespace уничтожает оставшиеся собственные дочерние процессы.

Проверка локального inference без daemon:

```sh
python3 -B tests/clients/run.py --probe-inference
python3 -B -m unittest discover -s tests/clients -p 'test_*.py'
```

`--probe-inference` **не подключает MCP**: `scope: inference-fixture-only` нельзя
выдавать за принятую совместимость. Regression tests runner также не заменяют
product acceptance. Полный Rust gate выполняет интегратор после завершения
параллельных изменений; runner сам Cargo не вызывает.

## Доказательства и границы

2026-12-02 проверены безопасные `--version`/`--help` установленных клиентов;
обнаружены документированные private/standalone flags. Первоначальный
`--probe-inference --client all` был только inference smoke. После готовности
продуктового daemon выполнены настоящие проверки:

- Health обоих клиентов PASS: `/tmp/opencode/dutkit-clients-nsxv8zyp/report.json`.
  OpenCode вызвал `dutkit_lab_health`, Codex — `mcp__dutkit.lab_health`.
  Оба получили `ok: true`, `backend: mock`, `devices: 3`, `ready_adapters: 3`,
  `version: 0.1.0`. Native client events также подтверждают completed tool calls.
- Health обоих клиентов + cross-lease PASS:
  `/tmp/opencode/dutkit-clients-3yn3wd0_/report.json` (финальная проверка с
  сопоставлением native completed event и inference tool output).
  MCP Alice получила `bench-board-01` с UART/probe members. CLI Bob получил
  `BUSY`, exit 4; после release Alice, acquire/release Bob прошли успешно.
- Ошибки подготовки были в harness, не в product: преждевременный management
  catalog, Responses namespaces, явное approval только health и Codex wrapper
  `Wall time: ... seconds\nOutput:\n` вокруг настоящего JSON tool result.
  Parser снимает только этот anchored wrapper, произвольный prose не принимает.
- Codex выводит nonfatal metadata warning для synthetic model `fixture` и
  использует fallback model metadata; это не ошибка MCP и не реальная модель.

Runner не компилировал source и не менял product. Запись нового запуска содержит
commit, отметку возможного dirty tree, ОС/архитектуру и SHA-256 переданных binaries;
commit не следует считать точным source snapshot при uncommitted changes.
Полный Rust gate выполняет parent; docs-only check не является code acceptance.
Финальная проверка: 13 Python regression tests PASS, включая namespace/wrapper,
private permissions и отказ принимать assistant text вместо native tool event;
`python3 .agents/scripts/check.py --docs-only` PASS (Rust skipped),
`git diff --check` PASS. Проверенный хост — Linux x86_64,
kernel `7.3.4-3-MANJARO`; точные binary hashes находятся в указанном report.

Cross-lease проверяет только описанный конфликт и release, не весь lease lifecycle.
Эти сценарии не проверяют UART/jobs, отрицательную аутентификацию,
изоляцию чужих MCP sessions, operator peer UID, SSH/NAT, restart/revocation,
реальное оборудование или завершённость PoC. Эти проверки остаются отдельными
обязанностями product/API gate. Подключение только catalog не заменяет tool call.

## Источники и проверенные CLI-контракты

Прочитаны актуальные официальные страницы 2026-12-02:

- [OpenCode CLI](https://opencode.ai/docs/cli): private `--standalone`.
- [OpenCode API](https://opencode.ai/docs/api): `/api/mcp`.
- [OpenCode MCP](https://opencode.ai/docs/mcp-servers): `mcp.servers`, headers,
  `oauth: false`, `codemode: false`, `protocol: legacy`, timeout.
- [OpenCode config](https://opencode.ai/docs/config) и
  [providers](https://opencode.ai/docs/providers): V2 provider package, local baseURL.
- [Codex MCP](https://developers.openai.com/codex/extend/mcp.md): HTTP bearer env,
  required server, tool allowlist и timeouts.
- [Codex config](https://developers.openai.com/codex/config-reference): CODEX_HOME,
  custom provider с Responses, local base_url, отключённые retries/compression.
- [Codex 0.172.0 protocol source](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/protocol/src/models.rs):
  `ResponseItem::FunctionCall` с отдельными `name` и `namespace`.
- [OpenCode models](https://opencode.ai/docs/models): `capabilities.tools: true`.

На хосте подтверждены help: `opencode serve`, `opencode api`, `opencode mcp list`,
`opencode run`, `codex exec`, `codex mcp`, `codex app-server`. Никакие login/auth,
service mutation или установка пакетов не выполнялись.
