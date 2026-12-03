# План разработки

Ближайшая демонстрация — [передача одного стенда между двумя клиентами](adr/0014-stand-lease.md):
первый работает штатным инструментом, второй получает стенд только после
подтверждённого отзыва доступа первого. Эта проверка ещё не выполнена.
Предложенный [план переработки и задачи](stand-lease-plan.md) начинается
с проверки отзыва открытого соединения на виртуальном UART.

Текущий программный результат: **проверенный локальный mock PoC** — TOML-only
конфигурация, выдача/отзыв credentials, реальные HTTP/MCP/CLI, private UART logs,
идемпотентные exchange jobs и локальный Unix operator flow. Проверены реальные
OpenCode/Codex inventory/logs/exchange и общий job key, а не только SDK fixtures.
См. [quickstart](quickstart.md) и [актуальный handoff](../.agents/handoffs/0019-frozen-mock-poc.md).

Продолжения D/E/E2: ambiguity-safe synthetic inventory matching, typed topology,
review-only systemd/sshd templates и managed-file manifest/backup/recovery ядро.
CLI init/setup --plan/doctor и private-file `managed --apply` не означают готовый OS installer. Отдельная
[Docker SSH-приёмка](topology-acceptance.md) фиксирует только выполненную матрицу.
Физические adapters и UART collector, настоящий systemd/udev lifecycle и
release trust/миграции не объявляются завершёнными. Fixed timed mock проверен
отдельно; опубликованный baseline прошёл native software CI на x86_64/aarch64.

Ниже — историческая последовательность срезов; полный MVP не принят.

## Текущая проверенная программная область

Это карта доказательств, **не автоматическая приёмка этапов владельцем**.
Актуальные commands/hashes/counts находятся в
[handoff 0019](../.agents/handoffs/0019-frozen-mock-poc.md).

| Этап | Что проверено без физического оборудования | Что ещё не доказано/не согласовано |
|---|---|---|
| A/B1/B2 | Strict TOML, DTO/policy, durable groups/leases/jobs/recovery, actual authenticated HTTP/MCP/CLI | Физические adapters; прочие этапы не следуют из этого PASS |
| C | Private ring/cursors, fixed exchange jobs, background fixed mock ticks, fresh file authority per append/dispatch, graceful drain | Настоящий UART/PTY collector как product backend, открытие порта/DTR/RTS и аппаратные faults |
| D | Ambiguity-safe snapshots, approved-catalog binding review, mock debug status | Host discovery и утверждённые реальные USB/debug devices; matched не значит ready |
| E | Typed topology, 7 transport-сценариев, connect/status, native client proposals, local/gateway doctor, [metadata-only transport logs](component-logs.md), [LAN-01 с product setup/apply на compute](vm-acceptance.md#three-guest-lan-01-pass) и generated [NAT-01](vm-acceptance.md#generated-nat-01-pass), [NAT-02](vm-acceptance.md#generated-nat-02-pass), [NAT-03](vm-acceptance.md#generated-nat-03-pass), [COLOC-01](vm-acceptance.md#generated-coloc-01-pass), [COLOC-02](vm-acceptance.md#generated-coloc-02-pass), [COLOC-03](vm-acceptance.md#generated-coloc-03-pass) в Debian 13 VM | Общий installer, product NAT/gateway provisioning, полная проверка отказов и восстановления по §2.4 |
| E2 | Exact-approved private nested files, process-crash recovery, foreign preservation, [offline Ed25519 review](release-bundles.md), [binary upgrade и rollback одной private mock-пары без миграции](vm-acceptance.md#private-mock-upgrade-and-binary-rollback-pass), [удаление compute LAN unit и recovery](vm-acceptance.md#product-compute-uninstall-apply-and-recovery-pass) | Общий installer, production trust root/rotation, migration и rollback DB policy |

Для оставшегося product upgrade нельзя молча выбирать signing key, менять public
release/migration contract или выдавать manual VM fixture за product installer.
[ADR 0010](adr/0010-release-trust-and-migration-policy.md) частично принят для
offline verification/review-only; остальная политика остаётся предложением. Независимые software проверки
продолжаются без физического I/O и изменений служб разработческого хоста.

## Историческая последовательность оснований

Состояние: реализован первый независимый срез A — workspace, строгая конфигурация,
входные DTO/коды ошибок, role/capability policy, mock и часы. Теперь есть mock gateway;
ни один этап целиком пока не принят. См. [срез A](stage-a.md).
Продолжение A: явные группы конфигурации, immutable catalog и process-local
наблюдения identity/availability/generation; это ещё не leases/registry/recovery B1.
Начат B1: SQLite safety journal/jobs/audit, сохраняемые recovery-блокировки,
group leases/TTL, snapshots и policy/lease checks, serialized mock worker/read.
Продуктовые HTTP/MCP/CLI реализованы в ограниченном mock-срезе B2; реальное
оборудование и authenticated operator socket впереди. Mock-control reconciliation и актуальность credentials
реализованы как независимые основы, не согласование provisioning.
См. [срез B1](stage-b1.md), [leases](group-leases.md), [worker](mock-worker.md).
Внутренняя [инвентаризация worker](worker-inventory.md) добавляет безопасную
проекцию каталога/наблюдений/групповых leases и recovery без аппаратного I/O.
См. [mock reconciliation](mock-reconciliation.md),
[внутреннюю авторизацию](internal-authentication.md) и предложенный
[ADR 0005](adr/0005-internal-auth-and-recovery-seams.md).
Отдельно реализована локальная [CLI config validate](cli-config-validation.md).
[HTTP/rmcp probe](mcp-compatibility-spike.md) проверен только как test target,
не продуктовый API/daemon. Его продолжение — [реальный gateway](http-mcp-cli.md):
file-backed auth, OpenAPI, HTTP/MCP/CLI, legacy/discover и сквозной конфликт acquire.
Проверены [OpenCode 2.2.7 и Codex 0.172.0](client-acceptance.md), полный native и
Docker source-build gate: 216 Rust tests. Provisioning CLI/UART/operator ещё впереди.
Механическая основа C — [bounded byte ring и виртуальная PTY](byte-ring.md);
collector, публичные UART privacy/cursor semantics и реальная плата впереди.
Финальная проверка выявила и устранила [гонку startup ownership](storage-ownership.md)
на Linux; сохраняются SQLite EXCLUSIVE и требование защищённого runtime-каталога.

## Основные требования к размещению

Владелец утвердил 2026-12-02 четыре совмещаемые роли: `gateway`, `compute`,
`workstation`, `bastion`. Роль не равна машине: хост может выполнять несколько
ролей. Инженер работает за gateway, compute или отдельным workstation;
gateway/compute/workstation могут быть за независимыми NAT. Два канала —
инженер → сессия агента и агент → аппаратура — проходят через OpenSSH bastion,
без публичных MCP/API listeners. См. TOP-01–09, матрицу LAN-01/NAT-01–03/COLOC-01–03
в [спецификации §2](dutkit-spec.md) и [ADR 0004](adr/0004-deployment-roles-and-nat.md).
Это обязательные требования целевого MVP, **пока не реализованные**.
Архитектурная основа: gateway — MCP/API-сервер инструментов, compute — клиент;
SSH-инициатор не меняет этих ролей. В LAN compute делает local forwarding к
gateway, при NAT gateway и compute делают reverse forwarding своих сервисов
на bastion. В этапе E обязательны forwarding-only профили и отрицательные тесты:
машинные credentials не дают shell/exec/SFTP или доступ к посторонним портам.

### Последовательность транспортного среза E

1. Согласовать явный host/role-set и маршрут, аккаунты/ключи и поддерживаемые
   версии OpenSSH; отдельно задать машинный транспорт и SSH инженера.
2. Реализовать typed lifecycle plans и диагностику для **LAN-01**: workstation →
   compute, compute → gateway с local forwarding. Приёмка на mock с настоящими
   CLI/MCP, отдельной API-аутентификацией и отрицательными SSH-тестами.
3. Добавить bastion-профили: gateway reverse MCP/API, compute reverse SSH и
   local MCP/API, workstation jump к compute. Выполнить NAT-01–03 с запрещённым
   входящим доступом к private hosts и loopback-only reverse listeners.
4. Проверить COLOC-01–03, конфликты портов, host keys, независимый разрыв каналов,
   сохранение tmux/zellij, fail-closed recovery. Отзыв ключей и завершение уже
   открытых соединений проверять отдельно.
5. Проверить повторный setup, отключённые службы, сохранение чужих конфигов и
   диагностический вывод. Зафиксировать версии, команды и результаты матрицы.

Фактическая transport-приёмка LAN-01/NAT-01–03/COLOC-01–03 выполнена в отдельных
Docker namespaces: см. [протокол](topology-acceptance.md). Отдельно проверен
[трёххостовый сценарий LAN-01 с product setup/apply](vm-acceptance.md#three-guest-lan-01-pass).
В LAN-01 также подтверждён [запрет reverse forwarding](vm-acceptance.md#запрет-reverse-forwarding-в-lan-01-pass)
при работающем MCP через local forward.
[Несовпадение ключа gateway в LAN-01](vm-acceptance.md#несовпадение-ключа-gateway-в-lan-01-pass)
проверено на product-installed compute unit; возврат исходного pin восстановил MCP.
[Неавторизованный клиентский ключ в LAN-01](vm-acceptance.md#неавторизованный-клиентский-ключ-в-lan-01-pass)
отклонён gateway; возврат штатного ключа восстановил MCP без изменения unit.
[Конфликт порта LAN-01](vm-acceptance.md#конфликт-локального-порта-в-lan-01-pass)
проверен на установленном unit: чужой listener сохранился, MCP восстановился после освобождения порта.
[Аутентификация MCP и HTTP API в LAN-01](vm-acceptance.md#аутентификация-mcp-и-http-api-через-туннель-lan-01-pass)
проверена через штатный local forward для отсутствующего, неверного и действительного токена.
[Обрыв инженерского SSH в LAN-01](vm-acceptance.md#обрыв-инженерского-ssh-и-восстановление-tmux-в-lan-01-pass)
проверен при работающем MCP на compute и переподключении к сохранённой tmux-сессии.
[Остановка и запуск MCP-туннеля LAN-01](vm-acceptance.md#обрыв-и-восстановление-mcp-туннеля-в-lan-01-pass)
проверены в одном инженерском SSH-соединении без перезапуска gateway.
[Запрет SFTP в LAN-01](vm-acceptance.md#запрет-sftp-в-lan-01-pass)
проверен для машинного аккаунта compute с работающим MCP через local forward.
[Политика PTY в LAN-01](vm-acceptance.md#политика-pty-в-lan-01-pass)
проверена для машинного аккаунта gateway и инженерской сессии на compute.
[Запрет agent forwarding в LAN-01](vm-acceptance.md#запрет-agent-forwarding-в-lan-01-pass)
проверен с гостевым `ssh-agent` и работающим local forward.
[Запрет X11 forwarding в LAN-01](vm-acceptance.md#запрет-x11-forwarding-в-lan-01-pass)
проверен с гостевым `DISPLAY`; MCP остался доступен через тот же проброс.
[Запрет TUN forwarding в LAN-01](vm-acceptance.md#запрет-tun-forwarding-в-lan-01-pass)
проверен по эффективному `PermitTunnel no` и ответу gateway при работающем MCP.
[Конфликт аренды и TTL в LAN-01](vm-acceptance.md#конфликт-аренды-и-ttl-через-mcp-в-lan-01-pass)
проверены MCP-вызовами двух пользователей через установленный local forward.
[Перезапуск gateway при активной аренде в LAN-01](vm-acceptance.md#аренда-через-mcp-после-перезапуска-gateway-в-lan-01-pass)
проверен через тот же проброс: прежняя аренда отклонена до TTL, новую можно взять.
[Отзыв машинного ключа compute в LAN-01](vm-acceptance.md#отзыв-машинного-ключа-compute-в-lan-01-pass)
проверен отдельно от разрыва туннеля; возврат ключа восстановил доступ к MCP.
[Отзыв инженерского ключа в LAN-01](vm-acceptance.md#отзыв-инженерского-ключа-в-lan-01-pass)
проверен до и после отдельного разрыва SSH; возврат ключа позволил вернуться в ту же tmux-сессию.
[Запрет локального проброса к постороннему порту в LAN-01](vm-acceptance.md#запрет-локального-проброса-к-постороннему-порту-в-lan-01-pass)
проверен с машинным ключом compute при работающем MCP через разрешённый порт.
Для NAT-01 fixture установил и запустил [generated units и SSH policies
в Debian 13 VM](vm-acceptance.md#generated-nat-01-pass).
[Конфликт аренды и TTL в NAT-01](vm-acceptance.md#конфликт-аренды-и-ttl-через-mcp-в-nat-01-pass)
проверены MCP-вызовами двух пользователей через штатные SSH-пробросы.
[Перезапуск gateway при активной аренде в NAT-01](vm-acceptance.md#аренда-через-mcp-после-перезапуска-gateway-в-nat-01-pass)
проверен через штатный проброс: прежняя аренда отклонена до TTL, выдана новая аренда той же группы.
[Аутентификация MCP и HTTP API в NAT-01](vm-acceptance.md#аутентификация-mcp-и-http-api-через-туннель-nat-01-pass)
проверена через штатный проброс для отсутствующего, неверного и действительного токена.
[Остановка и запуск gateway-туннеля в NAT-01](vm-acceptance.md#обрыв-и-восстановление-gateway-туннеля-в-nat-01-pass)
подтвердили потерю и восстановление MCP без переподключения инженера.
[Обрыв инженерского SSH в NAT-01](vm-acceptance.md#обрыв-инженерского-ssh-и-восстановление-tmux-в-nat-01-pass)
проверен при работающем MCP на compute и переподключении к сохранённой tmux-сессии.
[NAT-02](vm-acceptance.md#generated-nat-02-pass) проверен с локальным
workstation+compute и без reverse SSH.
[NAT-03](vm-acceptance.md#generated-nat-03-pass) проверен на четырёх VM:
CLI обратился к gateway в живой инженерской SSH-сессии с workstation.
Для NAT-03 также проверены [обрыв и восстановление gateway-туннеля](vm-acceptance.md#обрыв-и-восстановление-gateway-туннеля-pass)
без разрыва инженерской сессии.
[Обрыв SSH workstation](vm-acceptance.md#обрыв-ssh-workstation-и-восстановление-tmux-pass)
не прервал доступ compute к MCP; инженер переподключился к той же tmux-сессии.
[Несовпадение ключа bastion](vm-acceptance.md#несовпадение-ключа-bastion-в-nat-03-pass)
заблокировало compute-туннель NAT-03; после возврата исходного ключа MCP
восстановился.
[Конфликт локального порта NAT-03](vm-acceptance.md#конфликт-локального-порта-в-nat-03-pass)
подтвердил отказ проброса без вытеснения чужого listener и восстановление MCP.
[Неподходящий клиентский ключ NAT-03](vm-acceptance.md#неподходящий-клиентский-ключ-в-nat-03-pass)
не прошёл аутентификацию compute → bastion; возврат штатного ключа восстановил MCP.
[Сгенерированные политики bastion в NAT-03](vm-acceptance.md#ограничения-sftp-и-пробросов-в-nat-03-pass)
отклонили SFTP и несогласованные пробросы, сохранив штатные SSH и MCP.
[Отзыв ключа compute в NAT-03](vm-acceptance.md#отзыв-ключа-compute-в-nat-03-pass)
проверен отдельно от принудительного разрыва уже работающего туннеля.
[Отзыв ключа gateway](vm-acceptance.md#отзыв-ключа-gateway-в-nat-03-pass)
и последующий разрыв туннеля проверены при сохранении инженерского SSH.
[Отзыв ключа workstation jump](vm-acceptance.md#отзыв-ключа-workstation-jump-в-nat-03-pass)
и отдельный разрыв SSH проверены при сохранении MCP на compute.
[Отзыв инженерского ключа на compute](vm-acceptance.md#отзыв-инженерского-ключа-на-compute-в-nat-03-pass)
завершил проверку отзыва и отдельного разрыва для четырёх SSH-ключей NAT-03.
[Политика PTY в NAT-03](vm-acceptance.md#политика-pty-в-nat-03-pass)
проверена для forwarding-аккаунтов bastion и инженера на compute.
[Запрет agent forwarding в NAT-03](vm-acceptance.md#запрет-agent-forwarding-в-nat-03-pass)
проверен для всех трёх forwarding-аккаунтов bastion.
[Запрет X11 forwarding](vm-acceptance.md#запрет-x11-forwarding-в-nat-03-pass)
подтверждён для тех же аккаунтов; штатные SSH и MCP сохранились.
[Запрет TUN forwarding](vm-acceptance.md#запрет-tun-forwarding-в-nat-03-pass)
подтверждён эффективным `PermitTunnel no` и серверным отказом у каждого аккаунта.
[Конфликт аренды и TTL в NAT-03](vm-acceptance.md#конфликт-аренды-и-ttl-через-mcp-в-nat-03-pass)
проверены реальными MCP-вызовами двух пользователей через сгенерированный туннель.
[Перезапуск gateway при активной аренде в NAT-03](vm-acceptance.md#аренда-через-mcp-после-перезапуска-gateway-в-nat-03-pass)
проверен через тот же туннель: прежняя аренда отклонена, новую можно взять.
[Аутентификация MCP и HTTP API через NAT-03](vm-acceptance.md#аутентификация-mcp-и-http-api-через-туннель-nat-03-pass)
подтверждена с отсутствующим, неверным и действительным токеном.
[COLOC-01](vm-acceptance.md#generated-coloc-01-pass) проверен на трёх VM:
локальный MCP на compute+gateway работал до и после остановки reverse SSH.
[COLOC-02](vm-acceptance.md#generated-coloc-02-pass) проверен в одной VM:
план без SSH, рабочий локальный MCP, аутентификация и аренда.
[COLOC-03](vm-acceptance.md#generated-coloc-03-pass) проверен на трёх VM:
на публичном TCP только SSH, один mock runtime и сохранение policy через туннель.
Полная VM/systemd-приёмка этапа E впереди.

## Решения до этапа A

- [x] Выбрать GitHub owner, видимость и лицензию: `petrovichkr`, public, Apache-2.0.
- [x] Выбрать имена: **DutKit**, `petrovichkr/dutkit`, CLI `dutkit`, daemon `dutkitd`.
- [x] Согласовать основу [ADR 0001](adr/0001-resource-model.md): групповые аренды,
  fail-closed recovery; процедура локального reconciliation согласована в ADR 0003,
  реализована для mock через Unix peer UID и exact-plan terminal approval.
- [x] PoC = один gateway и несколько клиентов; федерация вне PoC.
- [x] Определить модель аутентификации, provisioning/revocation credentials локального PoC,
  поддерживаемые MCP-клиенты и их версии. Выбрать `rmcp` после compatibility spike.
  Основа PoC согласована в [ADR 0006](adr/0006-poc-auth-policy-and-uart.md): OpenCode,
   Codex interoperability, файловые personal bearer до отзыва; gateway и клиенты
   проверены; `dutkitd credentials init/issue/revoke` и фактический daemon reload проверены.
- [x] Выбрать SQLite: rusqlite с bundled SQLite, см. [ADR 0003](adr/0003-sqlite-safety-journal.md).
- [x] Выбрать первую целевую Linux ОС: Debian 13 (ADR 0009), без автоматического
  заявления о полной VM/systemd/udev-поддержке. Для среза A зафиксирован Rust 1.88.0 /
  MSRV 1.88; см. [ADR 0002](adr/0002-stage-a-baseline.md).
- [x] `uart_test_exchange` возвращает job с обязательным principal-scoped
  idempotency key и exact-parameter deduplication (ADR 0008). Повторного I/O нет;
  persistent schema 3 сохраняет ключи и unknown outcomes при restart.
- [x] Согласовать локальное operator reconciliation для PoC: peer credentials,
  конкретная группа/ревизия, подтверждение safe stop mock и оператора, audit;
   процедура реализована только для mock с реальным Unix peer UID и interactive CLI,
   см. [operator socket](operator-socket.md).
- [ ] Уточнить UART read: сбор во время отсутствия lease, курсор после рестарта,
  очистка/доступ к логам предыдущего владельца, действие открытия порта на DTR/RTS.
  Privacy по lease, сбор только с lease, renew retention и overwritten truncation
   уже согласованы (ADR 0006); restart/cursor и test jobs программно реализованы.
   Настоящий порт и DTR/RTS остаются отдельным hardware-согласованием.
- [ ] Уточнить rollback миграций БД и источник доверия релизов для upgrade.

## Порядок реализации

| Этап | Результат | Проверка окончания |
|---|---|---|
| A | Workspace из пяти crates, конфигурация/DTO, policy, mock, clock abstraction; lockfile/toolchain | Строгая валидация, policy и mock tests; fmt/clippy/test в CI |
| B1 | Registry, SQLite leases/jobs/audit, groups, recovery | Конкуренция, чужая lease, TTL, рестарт, неуспешный cleanup |
| B2 | Авторизованные HTTP API + OpenAPI, CLI и rmcp tools/resources | Одинаковые результаты/ошибки; сквозной конфликт acquire CLI ↔ MCP |
| C | UART ring buffer/cursors и фиксированные test profiles | PTY: binary/UTF-8, truncation, timeout, cancellation; затем согласованная плата |
| D | USB inventory, debug status, identity checks | Ambiguous match, unplug/replug, многопортовый USB–UART; утверждённые устройства |
| E | init/discover/setup/doctor/connect/status/logs, явное размещение четырёх совмещаемых ролей, systemd/SSH templates для обоих каналов | Чистая VM, повторный setup, LAN-01/NAT-01–03/COLOC-01–03 на mock с реальным MCP/CLI, отрицательные SSH-тесты, обрывы/переподключение tmux/zellij, loopback-only ports, отсутствие TTY в обычных командах |
| E2 | Manifest, upgrade/uninstall, backup/rollback | Внешние изменения выявляются, чужие файлы сохраняются, отказ от подтверждения не меняет систему |
| F | Прошивка/питание/USB-IP и operator approval | Отдельный согласованный набор hardware-приёмок |

B2 на mock — первый сквозной демонстрационный срез, **не завершённый MVP**:
Definition of Done исходной спеки требует A–E2 с явно учтёнными hardware blockers.
Топология проверяется на mock независимо от реальных плат; hardware blockers
не заменяют и не отменяют обязательную матрицу §2.4. Точный CLI/config-синтаксис
набора ролей и provisioning согласовать до реализации этапа E.

## Проверки и публикация

Первоначально публикация была отложена до завершения **PoC**, а не полного MVP.
Локальная программная PoC-проверка теперь выполнена; владелец дополнительно явно
поручил при остановке сделать коммит и публикацию с AI co-authorship после
проверок/secret review. Это не приёмка полного MVP. Владелец согласовал локальный mock-only
PoC 2026-12-01: [границы и критерии](poc.md). B2 и ограниченный mock UART-срез C
составляют его основу; реальные платы, SSH-развёртывание и lifecycle вне приёмки PoC.
Впоследствии владелец разрешил программную Docker SSH/NAT-приёмку до публикации;
её отдельный протокол не расширяет границы локального PoC автоматически.
Локальный PoC сам по себе не доказывает соответствие целевому MVP или работу через NAT.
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
