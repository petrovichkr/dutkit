# Статическая приёмка сгенерированных SSH/systemd-шаблонов

Проверено 2026-12-02: **ограниченная parser/effective-policy и static-unit приёмка**, не запуск
installer, SSH-соединений или служб systemd. Дополняет
[transport-приёмку](topology-acceptance.md): та использует отдельные статические
fixtures, а эта проверка получает содержимое файлов от настоящего
`dutkit --output json setup --topology … --host … --plan`.

## Границы и безопасность

- Один принадлежащий задаче контейнер: immutable image ID, проверенные label
  `org.dutkit.test=topology` и ancestry точного Debian base digest.
- `--network none`, `--cap-drop=ALL`, resource limits; без host mounts, ports,
  Docker socket, privileged, host SSH/firewall/services и физического оборудования.
- Fixtures и report создаются в отдельном каталоге `/tmp/opencode` с mode 0700;
  TOML, generated files и report имеют mode 0600. Host key создаётся только
  внутри контейнера, не копируется наружу и удаляется вместе с контейнером.
- В контейнер передаются только явно выбранные generated `sshd/*.conf`,
  `systemd/*.service` и собственный baseline. Пути из плана не исполняются и не применяются к хосту.
  Команды ограничены тайм-аутами, весь запуск — 15 минутами, без скрытых retries.
- Include помещён перед Match-compatible baseline defaults. Глобальные HostKey,
  Port, ListenAddress, UsePAM и Subsystem заданы до Include: `Match all`
  сбрасывает условие, но не делает последующие global-only directives допустимыми.

## Сценарии и независимые ожидания

| Fixture | Проверенные планы | Проверенный SSH-профиль |
|---|---|---|
| LAN | gateway, compute, workstation | machine: только local, PermitOpen `127.0.0.1:9411`, PermitListen none |
| NAT | gateway, compute, workstation, bastion | gateway_forward: remote/listen 29413; compute_forward: оба направления, open 29413/listen 2413; workstation_forward: local/open 2413 |
| Полное совмещение | один host со всеми четырьмя ролями | Нет generated SSH drop-ins или transport systemd units |

Порты намеренно отличаются от примера конфигурации. Ожидания заданы fixtures,
а не скопированы из `restrictions` или текста generated files.
На каждом host baseline с generated Include проходит `/usr/sbin/sshd -t -f`.
Для каждого matching machine user и отдельно engineer выполняется
`sshd -T -C user=…,host=fixture.example.test,addr=127.0.0.1`.

Точная effective projection проверяет MaxSessions 0, ForceCommand false,
publickey-only authentication, отсутствие PTY/agent/X11/TUN/stream-local forwarding,
GatewayPorts no, точные AllowTcpForwarding/PermitOpen/PermitListen без лишних прав.
Engineer сохраняет baseline MaxSessions 10, ForceCommand none, разрешённые PTY,
agent/X11 и собственный запрет TCP forwarding: Match-ограничения machine user
не протекают на постороннего пользователя. NAT одновременно проверяет три
разных аккаунта в одном Include set, а не каждый fragment в изоляции.

## Воспроизведение и результат

```sh
python3 -B -m unittest discover -s tests/topology -p 'test_*.py'
python3 -B tests/topology/generated.py \
  --dutkit target/release/dutkit \
  --image sha256:4d96109c89c7255fa87f817ab7681c1d40be580ae2846e7236cdbf98c613abdc \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

Фактический повторный run: **8 host plans PASS**, 4 matching machine projections
и 8 engineer projections PASS; cleanup PASS. OpenSSH server/client:
`1:10.0p1-7+deb13u4`. CLI: `dutkit 0.1.0`, SHA-256
`d11c882125e068fb04558733699260095a017b668904b2b9b92ebb5248c1378c`.
Private report: `/tmp/opencode/dutkit-generated-21kz7i4u/report.json` содержит
версии, hashes generated fragments/units, проверенную projection, unit exit/diagnostics и результат cleanup,
без raw keys/credentials. Это локальное свидетельство, не tracked runtime artifact.

TDD: checkpoint `f85cd77` — RED отсутствующего модуля `generated`; затем GREEN
18 новых unit guards и настоящий OpenSSH/systemd run; полный Python topology
suite — **43 PASS**. `git diff --check` PASS. Полный
`python3 .agents/scripts/check.py` прошёл documentation/structure, затем остановился
на `cargo fmt --check` в одновременно изменяемых другими задачами Rust-файлах
lifecycle/product_gateway; эти файлы не входят в данный срез и здесь не изменялись.
Clippy/Rust tests этим запуском не достигнуты: интеграционный gate повторяет parent.
Начальные интеграционные отказы
были ошибками test setup: docker cp сохранял UID и закрывал root доступ к 0700
fixture при dropped capabilities; NAT fixture повторно использовал key path
инженера для jump. Исправлены только fixtures/harness: streaming под container
user и отдельные key paths. Product Rust не изменён; generated SSH-дефектов
в этом запуске не обнаружено.

## Статическая проверка systemd units

В том же контейнере доступен `systemd-analyze` **257.13-1~deb13u1**. Проверены
`--version` и `--help`; каждый unit, полученный от CLI, сохранён без правок
содержимого в собственном fixture directory и отдельно передан:

```sh
systemd-analyze --generators=no --man=no --no-pager verify /fixture/CASE/systemd/UNIT.service
```

`verify` строит внутренний test manager, не подключается к PID 1 и не запускает
ExecStart. Generators явно отключены; dependency errors не подавляются
(`--recursive-errors=no` не используется). Man-page checks отключены, поскольку
они не являются проверкой корректности unit. Flag `--offline=yes` в systemd 257
предназначен только для `security`: первая попытка с ним получила exit 1 и
точную диагностику `Option --offline= is only supported for security right now.`
Это зафиксировано как FAIL, не SKIP/PASS, в предыдущем private report
`/tmp/opencode/dutkit-generated-uz_alcgx/report.json`; после исправления опций
выполнен новый полный запуск. Generated product contents не менялись.

Проверено **ровно 3 generated units**, каждый exit 0 и пустая диагностика:

| План | Unit |
|---|---|
| lan-compute | dutkit-lab-compute-gateway.service |
| nat-gateway | dutkit-lab-gateway-bastion.service |
| nat-compute | dutkit-lab-compute-bastion.service |

Остальные пять host plans содержат ноль units: `not-applicable`, а не
безусловный `not-run`. Ожидаемые counts заданы независимо от generated files.
Отдельный container-only negative unit с отсутствующим ExecStart executable
получил **exit 1**, с конкретной диагностикой `Command … is not executable`.
Этот контроль отличает реальную проверку executable от фиктивного успеха
или произвольной ошибки окружения. В report сохраняются exit, hash и максимум
4096 символов redacted diagnostics на unit. Любой nonzero для generated unit
делает host case и весь запуск FAIL. Missing verifier также не считается PASS.

TDD продолжения: `613be22` — runtime RED безусловного `not-executed` и отсутствующих
selection/verifier helpers; затем GREEN guards, 3 actual generated units и
negative executable control. Ни одна служба не стартовала и не перезагружалась.

## Что не доказано

Не выполнялись generated systemd units, daemon/session/forward connections,
host provisioning, VM/systemd lifecycle, revocation открытых соединений или
физический I/O. Static verify не подтверждает доступ к key/known-host files,
права реального service user, sandbox runtime или успешный запуск SSH.
Реальные forwarding/session negatives остаются свидетельствами отдельной
статической transport matrix, не автоматически generated profiles. Серверный
PermitListen не проверяет destination reverse-туннеля на клиенте.
Этап E, полный MVP и целевая VM-приёмка не объявляются завершёнными.
