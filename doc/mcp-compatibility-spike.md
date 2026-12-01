# Compatibility spike: официальный rmcp для B2

Дата проверки: 2026-12-02. Статус: исследование исходников, изолированный
SDK-пример и воспроизводимый **test-only** сетевой fixture в репозитории;
**не приёмка B2/PoC и не выбор публичной модели аутентификации**.
На первом этапе Cargo/code не менялись. В продолжении добавлены закреплённые
dev-dependencies, lockfile и integration tests; продуктовые transport handlers,
worker/core/auth/lib/binaries этим срезом не изменялись.
Основа требований: [PoC](poc.md), [roadmap B2](roadmap.md),
[спецификация §3–6 и §9](dutkit-spec.md).

## Вывод

`rmcp = "=3.12.0"` — технически подходящий кандидат для следующего B2-среза:
официальный SDK, заявленный MSRV 1.88, реальная компиляция server/client Streamable
HTTP с Axum на закреплённом Rust 1.88.0. SDK закреплён только для test-only
fixture; выбор для продукта остаётся **условной рекомендацией**:
версии целевых внешних MCP-клиентов ещё не согласованы
и их совместимость не проверялась. Одной компиляции недостаточно для выбора
по критериям PoC.

Критические условия интеграции:

- Аутентифицировать каждый HTTP-запрос до передачи в SDK, включая GET/DELETE,
  а не только initialize/tools. Авторизация tools/resources — через общий core.
- Извлекать principal из текущего HTTP request extension, не из аргументов,
  `clientInfo`, `_meta`, `peer_info` или сохранённого состояния initialize.
- Явно включить Origin-проверку: безопасная конфигурация не равна Default SDK.
- Legacy session ID не связан SDK с principal; нужен отдельный guard либо
  отдельно согласованный stateless-профиль. Нельзя считать session ID credential.
- Request-scoped context переживает `await`, но сам не обновляет отзыв credentials
  или роль во время ожидания. Нужна отдельная проверяемая freshness-семантика.

## Воспроизводимый сетевой fixture в репозитории

Продолжение исследования проверяет настоящий loopback TCP, официальный SDK
с обеих сторон и общий worker через существующий credential-bound
`AuthenticatedClient`, а не только compile example. Raw `MockClient` и asserted
`AccessContext` в transport fixture не используются.
Точка запуска — [integration test](../crates/dutkitd/tests/transport_probe.rs);
реализация строго под test target:
[cases](../tests/transport_probe/cases.rs),
[fixture lifetime/client](../tests/transport_probe/fixture.rs),
[HTTP/MCP surface](../tests/transport_probe/surface.rs).
Ни один product entrypoint эти модули не подключает.

### Границы и схема

- `TcpListener` bind на `127.0.0.1:0`: ephemeral port принадлежит конкретному
  тесту. Данные/SQLite — в отдельном `TempDir`; тест закрывает SDK clients,
  MCP cancellation, Axum server и worker с ожиданием teardown. При panic Drop
  отменяет server и запрашивает остановку worker. Host service config не меняется.
- Зависимости `rmcp =3.12.0`, `axum =0.8.8`, `reqwest =0.13.5` подключены к
  `dutkitd` **только как dev-dependencies**; `serde`/`serde_json` также dev.
  Tokio dev features добавляют net/time к прежним rt/macros. Workspace lockfile
  разрешён на Rust 1.88.0. `cargo tree -p dutkitd --edges normal --locked`
  подтверждает отсутствие rmcp/Axum/reqwest в normal dependency graph daemon.
- `/probe/{operation}` — специально внутренний POST fixture HTTP endpoint,
  **не `/api/v1` и не публичный API/OpenAPI-контракт**. Он и MCP tools используют
  одну функцию typed dispatch, один worker/core и одинаковое domain envelope.
  Небольшие JSON projections не объявлены продуктовыми DTO; например lease
  возвращает только ID, не выдуманный UTC timestamp из monotonic deadline.
- MCP tools: `lab_list_devices`, `lab_get_device`, `lab_acquire`, `lab_renew`,
  `lab_release`, `job_status`, `job_cancel`. Схемы object/strict, runtime parsing
  через строгие Serde DTO, acquire использует существующий `AcquireRequest`.
  Resources: `lab://devices`, `lab://capabilities`, template/read
  `lab://jobs/{job_id}`. List/read получают current request context.
- Remote UART read/test/cursor endpoints и MockControl не предоставлены.
  Для job tests локальный setup перед сетевым сценарием выполняет один bounded
  fixture read как Bob и получает уже завершённый job. Поэтому cancel этого
  job возвращает `INVALID_ARGUMENT`; fixture не заявляет remote создание jobs,
  safe cancellation running hardware или полноценный UART-контракт.

### Test-only authentication и request freshness

В памяти теста хранится изменяемая map synthetic header credential → bound
`AuthenticatedClient`. `CredentialAuthority` и opaque credentials принадлежат
только test owner, не router/handlers. Это **не производственная provisioning API**,
не использует реальных секретов и не печатает значения credentials.
Router middleware на каждом request заново читает map, создаёт уникальный
request ID и кладёт bound client в HTTP extensions. Для проверки актуального
credential даже на unsupported HTTP methods выполняется read-only
`AuthenticatedClient::list_devices` (дополнительный inventory вызов fixture,
не отдельная production authentication архитектура). Отсутствующие,
неизвестные/повторные auth headers отклоняются до dispatch; Host должен точно
совпадать с ephemeral authority, любой присутствующий Origin запрещён.
Нет wildcard CORS, cookies, trust к proxy headers или owner из input.

В rmcp handlers извлечение trusted bound client из `Parts.extensions` происходит
после `yield_now().await`, не из захваченного initialize/peer state. Один и тот
же SDK peer/header последовательно сопоставляется с Alice/tester, Bob/tester,
Alice/observer, Alice/tester, затем отзывается. Проверяются чужая lease,
запрет observer acquire, read чужого/своего job resource и отказ tools/resources
после отзыва. Смена роли выполняется также через authority для уже связанного
client без замены mapping; revoke оставляет client в map, но последующие requests
всё равно отклоняются действующим worker authentication surface.

Дополнительный oneshot-barrier останавливает tools handler **после** middleware
проверки. Test owner отзывает credential и разрешает продолжение handler:
cached bound client возвращает `UNAUTHORIZED`, acquire не меняет lease state.
Это проверяет реальную auth admission после middleware/await; обработка tickets
на actual worker dispatch также используется из существующего production seam,
но отдельная queue-race доказательная проверка относится к authenticated-worker
tests другого среза. Публичный provisioning/revocation контракт не принимается.

Fixture использует `legacy_session_mode(false)`, JSON responses и SDK lifecycle
`Discover` с `2026-07-28`. Это локальная настройка проверочного сценария, **не
выбор product protocol profile или поддерживаемых внешних клиентов**.
Legacy session binding/SSE isolation здесь не подтверждаются. Авторизованные
GET/DELETE получают 405; без credentials middleware возвращает 401 для
GET/POST/DELETE/OPTIONS/PUT/HEAD/PATCH ещё до SDK method routing.

### Retry и выполненные проверки

У SDK test client явно `reinit_on_expired_session(false)`; у underlying reqwest
`.retry(reqwest::retry::never())`, redirects отключены, `.no_proxy()`, request
timeout 5 s. Нет sleeps/startup polling/application retries. Listener уже bound
до запуска клиента; отзыв синхронизирован oneshot-barrier и `tokio::join!`.
Отдельный simultaneous acquire test ставит HTTP/Alice и MCP/Bob на общий
`tokio::sync::Barrier(3)`: третий участник открывает старт только после готовности
обоих futures. После старта идут два настоящих независимых сетевых запроса к
разным интерфейсам одной платы. Проверяются ровно один `ok`, ровно один `BUSY`,
два handler calls без replay, сохранение lease, доступность независимой группы
и release успешным владельцем. `Unavailable`/`OUTCOME_UNKNOWN` не принимаются
за допустимый исход этой гонки и приводят к падению теста.

Отдельный failure injection подавляет результат **после** успешного acquire и
заменяет его HTTP 503. SDK получает ошибку, acquire handler-call counter равен ровно
1, а другой интерфейс той же физической группы остаётся leased. Это проверка
отсутствия replay при таком 503, не симуляция всех TCP failures или legacy
SessionExpired. Stateful recovery/retry SDK по-прежнему требует отдельной оценки.

Выполнено на Rust 1.88.0 / Linux x86_64:

```text
cargo test -p dutkitd --test transport_probe --locked
PASS: 9 passed; 0 failed (20 consecutive runs, 180 test executions)
cargo clippy -p dutkitd --test transport_probe --locked -- -D warnings
PASS
cargo tree -p dutkitd --edges normal --locked
PASS: no rmcp/axum/reqwest in daemon normal dependencies
```

Двадцать прогонов выполнены конечным Python driver: `range(1, 21)` запускает
указанный focused `cargo test` через `subprocess.run`, при первом nonzero driver
сразу завершается с ошибкой. Все 20 прогонов прошли: каждый раз 9/9 tests,
включая новую сетевую гонку. Это повторение test suite для обнаружения races,
**не retry операций в приложении**. Каждый прогон создаёт новые fixtures/ports/DB.
Итоговый полный repository gate выполняется основным срезом отдельно; этот
отчёт подтверждает focused commands, не подменяет общую проверку интеграции.

Сценарии: общий inventory и конфликт занятой физической группы в обоих
направлениях HTTP→MCP / MCP→HTTP (держатель успешен, другой интерфейс той же платы
получает BUSY, отдельная группа доступна); renew/release/get;
одновременная HTTP/MCP гонка после общего start barrier с одним успехом и BUSY;
чужие lease и observer denial; неизвестные поля/TTL 14/601; отсутствие/неверные
credentials для всех перечисленных MCP HTTP methods; плохие Host/Origin для
обоих транспортов; свежие principal/role для tools/resources; job ownership и
terminal cancel; отзыв после middleware; отсутствие replay после 503. `list_tools` публикует ровно семь
strict schemas; resources/templates читаются реальным SDK по сети.

Первый compile RED: отсутствовали новые fixture/surface modules; после их
добавления исправлены compiler diagnostics по owned tool name и `Id::as_str()`.
При переходе на `AuthenticatedClient` одновременный HTTP/MCP acquire дал
runtime RED: вместо ожидаемого BUSY второй запрос получил OUTCOME_UNKNOWN.
Причина в прежнем коде: `Authenticator::ticket/validate` использовал `try_lock`,
а dispatch держал тот же exclusive Mutex; `AuthError::Unavailable` становился
`JournalError::Unavailable`, который test envelope консервативно отображает в
OUTCOME_UNKNOWN. Основной auth-срез исправил это на shared RwLock reads для
admission/bounded dispatch и exclusive writes для issue/revoke/change_role.
Reader panic отдельно сохраняет fail-closed poisoning через atomic guard;
сам RwLock reader panic автоматически не poison-ит. Этот transport-срез
исходники auth/worker не изменял.

После исправления добавлен regression test
`simultaneous_http_and_sdk_acquire_has_one_winner_and_one_busy_without_replay`.
Он и остальные tests прошли 20 последовательных прогонов без продуктовых retries.
Таким образом, прежнее ограничение local SDK/HTTP гонки снято для проверенного
сценария без административной мутации authority. Writer contention/poison всё
ещё должны быть fail closed; это не обещание отсутствия `Unavailable` при любых
административных изменениях и не утверждение окончательного public error mapping.
Coverage measurement, внешние MCP-клиенты,
TLS/OAuth, OpenAPI, CLI↔MCP продуктовая приёмка, SSH/NAT и aarch64 не проверялись.

Для соседнего согласованного CLI-среза в workspace добавлен `clap =4.6.10`
с derive: `cargo info clap` и опубликованный `Cargo.toml` подтверждают MSRV 1.85,
edition 2024, точные `clap_builder =4.6.10`, `clap_derive =4.6.9`. Код CLI
выполняется другим срезом и не относится к test transport fixture.
По просьбе владельца соседнего PTY-среза lockfile также обновлён через
host-filtered `cargo metadata --offline` для прямой hardware **dev** dependency
`rustix =1.1.6` с features `pty/termios/event`; его исходники этим spike не менялись.

## Версии и происхождение исходного исследования

Запрос `https://crates.io/api/v1/crates/rmcp` на дату проверки вернул последним
неотозванным релизом 3.12.0, опубликованным 2026-11-26; предыдущим — 3.11.0
от 2026-11-17. Для обоих registry указывает `rust_version = 1.88`.
Исходник и сборка исследованы **для 3.12.0**, не для всей линейки и не для 3.11.0.

Скачаны опубликованные archives
[`rmcp 3.12.0`](https://crates.io/api/v1/crates/rmcp/3.12.0/download) и
[`rmcp-macros 3.12.0`](https://crates.io/api/v1/crates/rmcp-macros/3.12.0/download).
В `Cargo.toml` указан официальный repository
[`modelcontextprotocol/rust-sdk`](https://github.com/modelcontextprotocol/rust-sdk),
edition 2024, rust-version 1.88, Apache-2.0.
`.cargo_vcs_info.json` rmcp указывает commit
`e81f92432dd8411ee5f021707e998c4a08e68b12`, каталог `crates/rmcp`.
Registry checksum SHA-256:

```text
rmcp         fc4fa9a7558c480e1817c0f02e9a73782001ac1f47fb9d26cc073915963282ea
rmcp-macros  43c1bf063ba32333267a8bc282ec33ae0edf56bf74890118cb0c7bf910a7a1c0
```

Изолированный resolver 3 выбрал 148 packages, совместимых с Rust 1.88.
Основные фактически разрешённые версии (MSRV — metadata, не отдельный тест
каждой библиотеки на её минимальном compiler):

| Package | Версия | Заявленный MSRV |
|---|---|---|
| rmcp / rmcp-macros | 3.12.0 | 1.88 |
| axum | 0.8.8 | 1.78 |
| tokio | 1.54.1 | 1.85 |
| reqwest | 0.13.5 | 1.85.0 |
| schemars | 1.2.3 | 1.74 |
| tower | 0.5.3 | 1.64.0 |
| http | 1.5.0 | 1.57.0 |
| uuid | 1.26.1 | 1.85.0 |
| serde | 1.0.229 | 1.56 |
| serde_json | 1.0.154 | 1.71 |

Существенный нюанс: resolver не взял доступный `uuid 1.29.3`, требующий Rust
1.89.0. Поэтому фиксировать нужно проверенный **lockfile**, а не только rmcp;
обновление транзитивных зависимостей требует новой MSRV-проверки. В исходном
изолированном эксперименте совместное разрешение с DutKit не выполнялось;
продолжение с repository fixture выше уже проверяет workspace lockfile.

## Реальные API и evidence из опубликованного исходника

Ниже пути относительно `rmcp-3.12.0`; номера строк относятся к архиву crates.io.
Онлайн-копия для сверки: [исходники релиза на docs.rs](https://docs.rs/crate/rmcp/3.12.0/source/).

### Transport, Axum и клиент

- `Cargo.toml:124–192`: `server` и `transport-streamable-http-server`;
  клиент — `client` и `transport-streamable-http-client-reqwest`.
  У серверного transport нет обязательной зависимости от Axum: это Tower service.
  `macros` нужны при использовании `#[tool]`/router macros, но не для ручного
  `ServerHandler`. Не нужен feature `auth` просто для передачи bearer token.
- `src/transport/streamable_http_server/tower.rs:1473–1518,1554+`:
  `StreamableHttpService<S, M>` реализует
  `tower_service::Service<http::Request<B>>`; `new(factory, Arc<M>, config)`.
  Фабрика `Fn() -> Result<S, std::io::Error> + Send + Sync` не принимает HTTP request.
  Подключение `axum::Router::new().nest_service("/mcp", service)` компилируется
  с Axum 0.8.8. Principal нельзя захватывать в этой общей фабрике.
- `src/transport/streamable_http_client.rs:2215–2244,2322–2356`:
  `StreamableHttpClientTransport::with_client(client, config)`,
  `StreamableHttpClientTransportConfig::with_uri(uri)`,
  `.auth_header(token)` — **без префикса `Bearer `**; `.custom_headers(map)`.
  Reqwest implementation добавляет bearer через `bearer_auth`
  (`src/transport/common/reqwest/streamable_http_client.rs:122–138`).
  Это механизм передачи, не решение о формате/provisioning credentials DutKit.
- Config клиента содержит token и выводится через derived `Debug`;
  не логировать его целиком. Feature `auth` предоставляет OAuth-клиентские API,
  но его наличие не означает серверную авторизацию пользователя DutKit.

### Версии протокола — важное отличие от старых примеров rmcp

`src/model.rs:156–201`: `ProtocolVersion::LATEST = V_2026_07_28`,
`LATEST_WITH_INITIALIZE = V_2025_11_25`. В этой версии SDK новый протокол
использует discovery/per-request metadata вместо initialize/session.
`tower.rs:224–231,2178–2181`: `legacy_session_mode = true` действует только
для протоколов до 2026-07-28; новый обслуживается stateless независимо от флага.

Default сохраняет legacy session mode, но это не доказательство совместимости
с конкретным клиентом 2025 года. Нельзя переносить имена полей и типы из
примеров rmcp 0.x: здесь `ServerHandler::get_info` возвращает `ServerConfig`,
`call_tool` — `CallToolResponse`, `read_resource` — `ReadResourceResponse`.
Ограничивать поддерживаемые protocol versions или требовать новую per-request
metadata до выбора клиентов нельзя без отдельного согласования.

### Auth injection, контекст запроса и freshness

`tower.rs:1450–1471` документирует путь:
`RequestContext<RoleServer>.extensions.get::<http::request::Parts>()`, затем
`parts.extensions.get::<TrustedContext>()`.
Это **два уровня extensions**: Axum extension не автоматически становится
непосредственным rmcp `Extension<TrustedContext>`.
`rmcp::handler::server::tool::Extension<http::request::Parts>` также доступен
как extractor; его generic extraction описан в
`src/handler/server/common.rs:200–220`.

`tower.rs:2216–2223` вставляет свежие `Parts` для каждого request/notification
существующей legacy session; `2303–2304` — initialize;
stateless request также получает `Parts` (`2426`).
`src/service.rs:1273–1296`: `RequestContext` владеет extensions, id и cancellation
token. Их можно удерживать в асинхронном handler future после `await`;
изолированный тест это подтвердил для stateless tools/call.

Рекомендуемая граница B2, без выбора публичного auth-контракта: middleware
проверяет текущие credentials и кладёт доверенный внутренний context в request;
handler получает его из **этого** request, проверяет права и передаёт только
typed worker client. Отсутствие context — fail closed. Нельзя использовать
`_meta` или `peer_info` как источник authority.

Свежий request context не равен свежим правам в момент dispatch: `Parts` —
снимок, а SDK не знает о revocation/policy revision DutKit. После `await`, очереди
worker и до побочного эффекта нужна проверяемая модель актуальности. Возможные
механизмы — повторная проверка через authority handle или проверяемая revision /
срок действия; выбор остаётся открытым. SDK cancellation token также не доказывает
остановку hardware и не разрешает освобождать неопределённую операцию.

### Resources и строгие аргументы

`src/handler/server.rs:503–535`: `list_resources`, `list_resource_templates`,
`read_resource` получают `RequestContext<RoleServer>`. Следовательно, тот же
request-scoped auth доступен для `lab://devices`, `lab://capabilities`,
`lab://jobs/{job_id}`. Ресурсы и templates надо объявить в capabilities и
реализовать; наличие SDK не создаёт их автоматически. Права проверять и при list,
и при read; job URI не является credential. На этапе исследования исходников
resource runtime-тест не выполнялся; repository fixture выше добавляет SDK list/read.

`src/handler/server/tool.rs:26–33,242+`: typed arguments десериализуются через
Serde. Неизвестные **доменные** поля отвергаются только при строгом DTO
(`#[serde(deny_unknown_fields)]`), в том числе для пустого `{}`.
`src/handler/server/common.rs:95–100`: `schema_for_input::<T>()` возвращает
`Result<Arc<JsonObject>, String>`, а не непосредственно schema.
Тест подтвердил и runtime rejection `{"owner":"spoof"}`, и
`additionalProperties: false` для строгого DTO.

Это не обещание, что все протокольные JSON-RPC/MCP envelopes отвергают неизвестные
поля: расширяемые поля протокола отделять от строгих аргументов DutKit.
`src/handler/server/router/tool.rs:144–155` преобразует ошибки десериализации
аргументов в tool error content (`isError`), а не обязательно JSON-RPC error.
Общий domain envelope `{ok,request_id,data|error}` SDK не формирует: его отображение
и совпадение HTTP/CLI/MCP результатов требуется реализовать и проверить отдельно.

### Host, Origin, session и ограничения

`tower.rs:242–273,336–383,1306–1387,1955–1977`:

- Default Host allowlist: `localhost`, `127.0.0.1`, `::1`; проверка выполняется
  до маршрутизации по HTTP method. Есть `.with_allowed_hosts(...)`;
  пустая Host allowlist отключает защиту, а не запрещает всё.
- Origin по умолчанию **не проверяется**. `.with_allowed_origins(...)` с непустым
  списком включает проверку; `.enforce_origin_validation()` включает её даже
  с пустым списком (любой присутствующий Origin отклоняется). Отсутствующий
  Origin допускается. Host/Origin checks не заменяют аутентификацию и CORS policy.
- Для точного совпадения задавать authority/origin с явным портом: origin без
  порта в этой версии пока допускает любые порты (deprecated behavior).
  SSH forwarding не переписывает автоматически HTTP Host клиента; allowlist
  должна соответствовать согласованному endpoint, не wildcard.
- Встроенный предел POST body — 4 MiB (`tower.rs:54,296–301`), доступен
  `max_request_body_bytes`; это не согласованные лимиты DutKit. Rate limits,
  admission/concurrency и deadline остаются задачей приложения.

`src/transport/streamable_http_server/session/local.rs:34–85` хранит
`HashMap<SessionId, LocalSessionHandle>`, без principal. В обработчиках legacy
POST/GET/DELETE нет проверки владельца session:
`tower.rs:2183–2238,2038+,2506–2537`. Поэтому одной проверки «запрос
аутентифицирован» недостаточно: другой действующий пользователь с чужим
session ID не должен читать SSE, отправлять сообщения или закрывать session.
Для session mode нужен binding к аутентифицированному субъекту, проверяемый
**до** всех трёх методов, с определёнными cleanup/expiry/revocation правилами.
Сессионные event replay/store нельзя включать без аналогичной изоляции.
Это вывод из исходника, не выполненная атака на запущенный DutKit.

`src/transport/streamable_http_client.rs:2269–2293,2400–2416`:
`reinit_on_expired_session` по умолчанию true; определённые ordinary POST после
`SessionExpired` повторяются однократно. Для будущего клиента DutKit проверить
явное `.reinit_on_expired_session(false)` и не разрешать replay побочных эффектов
по неопределённому результату. SSE reconnect и повтор hardware operation — разные
события; общее утверждение «SDK никогда не повторяет POST» было бы неверным.

## Изолированный эксперимент и точные результаты

Каталог: `/tmp/opencode/dutkit-mcp-spike/probe` (вне репозитория, временный
исследовательский артефакт). Linux x86_64, kernel `7.3.4-3-MANJARO`, glibc 2.44;
`rustc 1.88.0 (6b00bc388 2025-06-23)`. Сетевые listeners, контейнеры, службы и
аппаратура не запускались: runtime requests проходили через Tower `oneshot`.

Manifest: edition 2024, rust-version 1.88; точные зависимости `axum =0.8.8`,
`tokio =1.54.1` (macros/rt-multi-thread/net), `serde =1.0.229` (derive),
`serde_json =1.0.154`, `tower =0.5.3` (util), `reqwest =0.13.5` (без defaults),
`http =1`. SDK-конфигурация:

```toml
rmcp = { version = "=3.12.0", default-features = false, features = ["server", "macros", "client", "transport-streamable-http-server", "transport-streamable-http-client-reqwest"] }
```

Команды и результат:

```text
cargo +1.88.0 check --manifest-path /tmp/opencode/dutkit-mcp-spike/probe/Cargo.toml
PASS: server service + Axum nest_service + client config
cargo +1.88.0 test --locked --manifest-path /tmp/opencode/dutkit-mcp-spike/probe/Cargo.toml
PASS: 4 passed; 0 failed
cargo +1.88.0 metadata --locked --offline --filter-platform x86_64-unknown-linux-gnu --format-version 1 --manifest-path /tmp/opencode/dutkit-mcp-spike/probe/Cargo.toml
PASS: versions/MSRV above
```

Четыре tests: `strict_argument_and_schema`, `client_transport_api`,
`host_and_origin_guards`, `request_extensions_survive_await_and_do_not_leak`.
Последний посылает два stateless legacy-version `tools/call` с разными trusted
extensions в один Router, выполняет `yield_now().await` в handler и проверяет
соответствующий identity в каждом ответе. Guard test проверяет 403 для чужого
Host и для чужого Origin при включённой проверке. Client test только создаёт
reqwest transport, не соединяется с endpoint и не выполняет MCP handshake.

Промежуточные ошибки probe исправлены, не скрыты: derive `JsonSchema` потребовал
`use rmcp::schemars;`; `schema_for_input` потребовал обработать `Result`.
Первый `metadata --offline` без target filter не прошёл из-за нескачанной
target-specific зависимости `bumpalo`; host-filtered metadata прошёл без загрузки
чужих платформ. TLS/OAuth features не собирались и не проверялись.

SHA-256 временных файлов после успешного запуска:

```text
Cargo.toml   62ed14d4f1c5770f264cf17e1a6eb0a679f1df4853919202ddbb207aaad344cf
Cargo.lock   135032b2546a648c3e720ad076b46053493aad78f86ca9f66f907b803cdb2cc7
src/main.rs  261037b107c3275fe4567d6ffd15c40f3826d5451af35abe56b884496ee61aee
```

Файлы probe не входят в продукт и не являются постоянным test suite. После
удаления временного каталога для воспроизведения потребуется заново создать
fixture; hashes фиксируют именно проверенный эксперимент, не заменяют его исходник.

## Что остаётся до выбора зависимости и приёмки B2

Отдельная проверка внешнего инструмента без установки: `node --version` на host
вернул `v20.20.2`; GET
`https://registry.npmjs.org/@modelcontextprotocol%2finspector/latest` вернул
`@modelcontextprotocol/inspector 2.17.0`, engines.node
`^22.23.4 || ^24.22.1 || >=26.12.1`. Текущий Node этому диапазону не соответствует.
Inspector не устанавливался и не запускался; произвольная старая версия вместо
согласованного клиента не выбиралась. Это environment blocker для текущего
Inspector, не evidence его работы или отказа протокола DutKit.

1. Согласовать конкретные внешние MCP-клиенты/версии и поддерживаемые protocol
   versions; выполнить initialize/discovery, tools/list/call, resources/list/read,
   ошибки и reconnect настоящими клиентами. Здесь этого evidence **нет**.
2. Согласовать authentication/provisioning/revocation и freshness на границе
   worker dispatch; отдельно — auth длительного GET/SSE и session binding либо
   stateless-профиль. Никакой публичный auth/provisioning контракт этим doc не принят.
3. Реализовать одинаковую policy для HTTP/CLI/MCP, не раскрывая MockControl или
   test hooks; проверить unknown fields, отсутствие/отзыв credentials, чужую
   lease/job/session, resource ACL, Host/Origin и body/rate limits.
4. Проверить queue/revocation race и запрет replay после неопределённого результата;
   не считать перенос request context доказательством актуальности credentials.
5. Проверить workspace lockfile/MSRV, Linux aarch64 и реальные внешние клиенты;
   зафиксировать полную клиентскую приёмку по PoC. SDK fixture на x86_64,
   даже успешный, не доказывает готовность B2, SSH/NAT, оборудования или всего PoC.
