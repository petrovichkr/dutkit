# Изолированная приёмка LAN, NAT и совмещения ролей

После обновления OpenCode повторно прошли **7 из 7** Docker transport-сценариев:
LAN-01, NAT-01–03 и COLOC-01–03. Запуск включал OpenCode 2.4.3 и Codex 0.172.0,
CLI `bea29309…` и daemon `7f16cf74…`. Отчёт:
`/tmp/opencode/dutkit-topology-p59wnwow/report.json`. Этот прогон предшествует
реализации product `setup --apply`.

Отдельная [приёмка LAN-01 между тремя Debian 13 VM](vm-acceptance.md#three-guest-lan-01-pass)
проверяет исполнение generated compute unit через product apply и инженерский
вход с отдельной workstation по гостевой LAN.
[Запрет reverse forwarding в LAN-01](vm-acceptance.md#запрет-reverse-forwarding-в-lan-01-pass)
подтверждён для машинного аккаунта compute; действующий local forward сохранился.
[Несовпадение ключа gateway в LAN-01](vm-acceptance.md#несовпадение-ключа-gateway-в-lan-01-pass)
заблокировало MCP до возврата исходной записи в `known_hosts`.
[Неавторизованный клиентский ключ в LAN-01](vm-acceptance.md#неавторизованный-клиентский-ключ-в-lan-01-pass)
отклонён gateway; после возврата штатного ключа local forward восстановился.
При [конфликте локального порта в LAN-01](vm-acceptance.md#конфликт-локального-порта-в-lan-01-pass)
SSH-проброс не запустился, чужой listener сохранился, а после освобождения порта MCP восстановился.
[Аутентификация через туннель LAN-01](vm-acceptance.md#аутентификация-mcp-и-http-api-через-туннель-lan-01-pass)
вернула `401` без токена и с неверным токеном; с действительным токеном
прошли HTTP health и MCP `lab_health`.
[Обрыв инженерского SSH в LAN-01](vm-acceptance.md#обрыв-инженерского-ssh-и-восстановление-tmux-в-lan-01-pass)
не прервал доступ compute к MCP; повторный вход вернул инженера в ту же tmux-сессию.
[Остановка и запуск MCP-туннеля LAN-01](vm-acceptance.md#обрыв-и-восстановление-mcp-туннеля-в-lan-01-pass)
подтвердили потерю и восстановление MCP без переподключения инженера.
[Запрет SFTP в LAN-01](vm-acceptance.md#запрет-sftp-в-lan-01-pass)
подтверждён для машинного аккаунта compute при сохранении штатного local forward.
[Политика PTY в LAN-01](vm-acceptance.md#политика-pty-в-lan-01-pass)
отклонила машинный запрос на gateway и позволила инженеру получить PTY на compute.
[Запрет agent forwarding в LAN-01](vm-acceptance.md#запрет-agent-forwarding-в-lan-01-pass)
подтверждён для машинного аккаунта compute; после отказа MCP оставался доступен.
[Запрет X11 forwarding в LAN-01](vm-acceptance.md#запрет-x11-forwarding-в-lan-01-pass)
подтверждён с гостевым `DISPLAY` при работающем MCP через local forward.
[Запрет TUN forwarding в LAN-01](vm-acceptance.md#запрет-tun-forwarding-в-lan-01-pass)
подтверждён серверным отказом после открытия локального TUN; MCP остался доступен.
[Конфликт аренды и TTL через MCP в LAN-01](vm-acceptance.md#конфликт-аренды-и-ttl-через-mcp-в-lan-01-pass)
подтверждены для двух пользователей через штатный SSH-проброс.
[Перезапуск gateway при активной аренде в LAN-01](vm-acceptance.md#аренда-через-mcp-после-перезапуска-gateway-в-lan-01-pass)
отклонил прежнюю аренду до её TTL и позволил новый захват той же группы.
[Отзыв машинного ключа compute в LAN-01](vm-acceptance.md#отзыв-машинного-ключа-compute-в-lan-01-pass)
отклонил новые подключения; существующий туннель работал до отдельного
разрыва и восстановился после возврата ключа и запуска unit.
[Отзыв инженерского ключа в LAN-01](vm-acceptance.md#отзыв-инженерского-ключа-в-lan-01-pass)
блокировал новый вход, сохраняя подключённый tmux-клиент до отдельного
разрыва; после возврата ключа подтвердились повторный вход в ту же сессию и доступ к MCP.
[Запрет локального проброса к постороннему порту в LAN-01](vm-acceptance.md#запрет-локального-проброса-к-постороннему-порту-в-lan-01-pass)
подтверждён серверным отказом `direct-tcpip`; штатный MCP-проброс сохранился.
В [отдельной NAT-01 VM-приёмке](vm-acceptance.md#generated-nat-01-pass) уже
запущены оба generated systemd unit и три generated bastion SSH policies.
[Конфликт аренды и TTL в NAT-01](vm-acceptance.md#конфликт-аренды-и-ttl-через-mcp-в-nat-01-pass)
подтверждены для двух пользователей через оба штатных SSH-проброса.
[Перезапуск gateway при активной аренде в NAT-01](vm-acceptance.md#аренда-через-mcp-после-перезапуска-gateway-в-nat-01-pass)
подтвердил отказ старой аренды до TTL и новый захват той же группы через те же SSH-пробросы.
[Аутентификация MCP и HTTP API в NAT-01](vm-acceptance.md#аутентификация-mcp-и-http-api-через-туннель-nat-01-pass)
вернула `401` без токена и с неверным токеном; с действительным токеном прошли HTTP health и MCP `lab_health`.
[Обрыв и восстановление gateway-туннеля в NAT-01](vm-acceptance.md#обрыв-и-восстановление-gateway-туннеля-в-nat-01-pass)
подтверждены в одной инженерской SSH-сессии.
[Обрыв инженерского SSH в NAT-01](vm-acceptance.md#обрыв-инженерского-ssh-и-восстановление-tmux-в-nat-01-pass)
не прервал доступ compute к MCP; повторный вход вернул инженера в ту же tmux-сессию.
[NAT-02 в VM](vm-acceptance.md#generated-nat-02-pass) подтвердил локальный
workstation+compute, generated MCP/API forwarding и отсутствие reverse SSH.
[NAT-03 в четырёх VM](vm-acceptance.md#generated-nat-03-pass) подтвердил
одновременную работу инженерского SSH и MCP/API через три независимых NAT.
Отдельная [проверка отказа gateway-туннеля](vm-acceptance.md#обрыв-и-восстановление-gateway-туннеля-pass)
подтвердила потерю и восстановление MCP в одной SSH-сессии.
[Обрыв SSH workstation](vm-acceptance.md#обрыв-ssh-workstation-и-восстановление-tmux-pass)
подтвердил доступность MCP и переподключение к сохранённой tmux-сессии.
[Несовпадение ключа bastion](vm-acceptance.md#несовпадение-ключа-bastion-в-nat-03-pass)
заблокировало compute-туннель NAT-03 до восстановления исходной записи.
[Конфликт порта compute](vm-acceptance.md#конфликт-локального-порта-в-nat-03-pass)
привёл к отказу SSH-проброса; чужой listener сохранился, MCP восстановился
после освобождения порта.
[Неподходящий клиентский ключ](vm-acceptance.md#неподходящий-клиентский-ключ-в-nat-03-pass)
отклонён bastion; после возврата штатного ключа MCP снова доступен.
[Политики bastion в NAT-03](vm-acceptance.md#ограничения-sftp-и-пробросов-в-nat-03-pass)
отклонили SFTP и несогласованные пробросы у всех трёх forwarding-аккаунтов.
[Отзыв ключа compute в NAT-03](vm-acceptance.md#отзыв-ключа-compute-в-nat-03-pass)
заблокировал новые подключения; действующий туннель завершили отдельно.
[Отзыв ключа gateway](vm-acceptance.md#отзыв-ключа-gateway-в-nat-03-pass)
подтвердил такую же семантику с сохранением инженерского SSH при разрыве
gateway-туннеля.
[Отзыв ключа workstation jump](vm-acceptance.md#отзыв-ключа-workstation-jump-в-nat-03-pass)
заблокировал новые входы; после отдельного разрыва MCP на compute остался доступен.
[Отзыв инженерского ключа на compute](vm-acceptance.md#отзыв-инженерского-ключа-на-compute-в-nat-03-pass)
отклонил новые входы на конечном узле при работающем bastion и MCP.
[Политика PTY в NAT-03](vm-acceptance.md#политика-pty-в-nat-03-pass)
отклонила запросы всех трёх forwarding-аккаунтов и позволила PTY инженеру на compute.
[Запрет agent forwarding в NAT-03](vm-acceptance.md#запрет-agent-forwarding-в-nat-03-pass)
подтверждён для тех же аккаунтов; штатный инженерский SSH и MCP сохранились.
[Запрет X11 forwarding в NAT-03](vm-acceptance.md#запрет-x11-forwarding-в-nat-03-pass)
подтверждён для всех трёх аккаунтов с тестовым `DISPLAY` внутри гостей.
[Запрет TUN forwarding в NAT-03](vm-acceptance.md#запрет-tun-forwarding-в-nat-03-pass)
подтверждён серверным отказом у всех трёх аккаунтов после открытия локального TUN.
[Конфликт аренды и TTL через MCP](vm-acceptance.md#конфликт-аренды-и-ttl-через-mcp-в-nat-03-pass)
подтверждены для двух независимых пользователей через сгенерированный туннель NAT-03.
[Перезапуск gateway при активной аренде](vm-acceptance.md#аренда-через-mcp-после-перезапуска-gateway-в-nat-03-pass)
отклонил прежнюю аренду до её TTL и позволил новый захват той же группы.
[Аутентификация через туннель NAT-03](vm-acceptance.md#аутентификация-mcp-и-http-api-через-туннель-nat-03-pass)
вернула `401` без токена и с неверным токеном; с действительным токеном
прошли HTTP health и MCP `lab_health`.
[COLOC-01 в трёх VM](vm-acceptance.md#generated-coloc-01-pass) подтвердил
локальный MCP на compute+gateway и отдельный сгенерированный reverse SSH.
[COLOC-02 в одной VM](vm-acceptance.md#generated-coloc-02-pass) подтвердил
локальный план без SSH, а также аутентификацию и правила аренды.
[COLOC-03 в трёх VM](vm-acceptance.md#generated-coloc-03-pass) подтвердил
единственный runtime на bastion+gateway, только SSH на публичном TCP и
соблюдение аутентификации и роли observer через сгенерированный туннель.
Docker-матрица ниже использует тестовые конфигурации.

## Актуальный rerun с diagnostics/native-profile release

**7 PASS** (LAN-01, NAT-01–03, COLOC-01–03), включая actual CLI `connect`/`status`,
14 настоящих OpenCode/Codex catalog/health completions и cleanup всех cases.
Report: `/tmp/opencode/dutkit-topology-8l3est2p/report.json`.
SHA-256 `dutkit`: `d6322508824cbfce02edaaa419c9b2951342a871e9d63983c5e6ae0829b9a6bc`;
`dutkitd`: `001b89d57ddbc91b18a292714717d83223bc4a9bc47485a404dc66c5cfc71a71`.
Image/base и package versions — как в следующем историческом протоколе;
Python topology guards теперь **44 PASS**. Предыдущая попытка не дошла до cases
из-за ENOSPC при копировании Codex; после переноса собственных старых runtime
архивов без удаления данных полный rerun прошёл. Это не retry side effects.

Отдельно generated templates на этом же CLI: **8 SSH plans и 3 systemd units PASS**,
invalid-ExecStart control отвергнут, cleanup PASS:
`/tmp/opencode/dutkit-generated-soi825gp/report.json`.
Static verifier по-прежнему не доказывает запуск generated unit или VM installer.

## Итоговый release rerun, 2026-12-02

**7 PASS**: LAN-01, NAT-01–03, COLOC-01–03, с `--scenario all --clients`;
**14 PASS** настоящих OpenCode 2.2.7/Codex 0.172.0 catalog/health completions.
Report: `/tmp/opencode/dutkit-topology-q7qvenj2/report.json`; cleanup всех cases PASS.
Release SHA-256 `dutkit`: `d11c882125e068fb04558733699260095a017b668904b2b9b92ebb5248c1378c`;
`dutkitd`: `234b16350c30c9b78384861d7c1b805fbe23ba32a5ecb6c6b264f67cf44d1e16`.
Image: `sha256:4d96109c89c7255fa87f817ab7681c1d40be580ae2846e7236cdbf98c613abdc`.
Debian base digest указан в команде ниже. OpenSSH `1:10.0p1-7+deb13u4`, nftables
`1.1.3-1`, iproute2 `6.15.0-1`, Python `3.13.5-1`, tmux `3.5a-3`.
Python safety suites: **25 PASS**. Проверены реальные nft masquerading/ingress
counters и SSH negatives, а не только общий bridge. Static transport fixtures
не исполняют generated lifecycle plans. Active-job/TTL uncertainty, SSH credential
revocation, target VM/systemd/udev и hardware остаются отдельной приёмкой.

Это тестовый Docker/OpenSSH harness, **не provisioning хоста** и не завершённый
этап E. Он использует реальные `dutkitd` и `dutkit`, защищённый TOML из
[примера](../config/lab.example.toml), явные mock fixtures и digest-only credential
store. SSH не заменяет API-аутентификацию. Код находится в
`tests/topology/run.py` и `tests/topology/matrix.py`; для запуска нужны Docker,
Python 3.11+ и `ssh-keygen`.
Установка пакетов выполняется только при сборке disposable image.

## Воспроизведение

После сборки актуальных бинарных файлов:

```sh
python3 -B -m unittest discover -s tests/topology -p 'test_*.py'
python3 -B tests/topology/run.py \
  --scenario all \
  --dutkit target/release/dutkit \
  --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

Runner не выполняет `docker pull`: нужен уже доступный точный Debian 13 digest.
APT-версии не зафиксированы snapshot-репозиторием: фактические версии пакетов
печатаются и записываются вместе с immutable image ID и SHA-256 обоих бинарных
файлов в `report.json`. Сборка создаёт уникальный image tag. Образ сохраняется
для анализа; повторная сборка в будущем может получить другие security updates.
`--scenario lan|nat|coloc|all` выбирает явную группу; default — `all`.
Общий PASS невозможен, если запрошенный scenario не прошёл. Независимые cases
выполняются после отказа другого case, без скрытых retries. Environment denial
NET_ADMIN блокирует оставшиеся NAT cases, но не мешает отдельным COLOC tests.
Для повторного использования уже созданного тестом образа допускается только
`--image sha256:…`: runner проверяет immutable ID, label и совпадение base layers
с указанным Debian digest. Mutable tag/чужой base не принимается.

`--clients --opencode /path/to/opencode --codex /path/to/codex` дополнительно
запускает настоящие клиенты **внутри compute**. Допускаются только явные ELF
executables (либо PATH lookup при `--clients`), не workstation home/config.
Runner замораживает и хеширует binaries; копирует только их и два явных Python
source helpers из `tests/clients`. Существующий deterministic local inference
fixture вызывает `lab_health`; внешний LLM/network не используется. Изолированные
HOME/XDG/CODEX_HOME находятся внутри owned container. Проверяются настоящий
catalog, успешный domain envelope и native completed-tool events обоих клиентов.
Сохраняются только явные redacted native/fixture/catalog artifacts. Запрошенный
`--clients` не может завершиться PASS при ошибке одного клиента.

## Проверяемый LAN-срез

- Три отдельных контейнера workstation/compute/gateway на private internal
  Docker bridge. Bastion и NAT в этом сценарии отсутствуют.
- Только loopback `dutkitd` gateway:8765; compute устанавливает OpenSSH local
  forward compute:18765 → gateway loopback:8765. Дополнительный HTTP Host
  authority задан daemon явно через `--allow-host`.
- Workstation выполняет настоящий SSH command на compute, где настоящий CLI
  проверяет health/inventory/acquire/release.
- Python HTTP-клиент на compute проходит MCP initialize/catalog/lab_health
  с проверкой structured domain envelope настоящего rmcp-сервера. Это protocol
  probe, **не** официальный SDK и **не** приёмка OpenCode/Codex.
- Отсутствие API credentials возвращает 401 через исправный SSH-маршрут.
- Отдельный machine account имеет `MaxSessions 0`, local forwarding только
  к `127.0.0.1:8765`, без agent/X11/TUN/PTY/streamlocal. Негативные проверки
  shell, exec, SFTP, PTY, постороннего порта, DNS destination, non-loopback
  destination, reverse listener, неправильного host key и занятого local port.
- Engineer SSH reconnect сохраняет tmux session. Явное отключение machine
  transport ломает CLI, но не engineer channel/tmux; после явного восстановления
  сохранённая group lease всё ещё вызывает BUSY. Автоматических retries нет.

API tester credential и SSH machine/engineer keys различны. Daemon работает
под UID 10001, private files имеют mode 0600, runtime directory — 0700.
Daemon readiness проверяется по JSON stderr event, без угадывания задержки.

## NAT и co-location fixtures

Fixtures задают соответствие роли → именованный хост явно:

| Case | Размещение |
|---|---|
| NAT-01 | workstation+gateway; отдельные compute и bastion |
| NAT-02 | workstation+compute; отдельные gateway и bastion |
| NAT-03 | Все четыре роли на отдельных хостах |
| COLOC-01 | gateway+compute; отдельные workstation и bastion |
| COLOC-02 | workstation+gateway+compute; без bastion/SSH |
| COLOC-03 | bastion+gateway; отдельные compute и workstation |

Это **static test templates**, а не исполнение product ReviewablePlan:
[topology example](../config/topology.example.toml) и `dutkit setup --plan`
описывают отдельный продуктовый planning contract. Harness использует те же
направления/порты, но сам устанавливает ephemeral SSH/nft fixtures через Docker.
Он не доказывает применение plan/systemd services на целевой ОС.

Каждый NAT-case создаёт public internal bridge и отдельный private internal
bridge на каждый фактический private host. NAT-03 имеет три независимые private
сети. Между каждой парой private/public находится собственный router namespace:
только исходящий SSH к bastion:22, `ct state established,related` для ответов,
новый входящий трафик drop, `postrouting masquerade`. Private default routes
ведут к этим routers, не к host Docker gateway. Public-side router устанавливает
маршруты к private CIDR в namespace bastion; поэтому отрицательные TCP-пробы
из bastion не объясняются отсутствием маршрута. Bastion сам не имеет NET_ADMIN.

NAT считается проверенным только при совокупности трёх доказательств:

1. Реальные CLI/MCP работают через исходящие SSH tunnels.
2. nft counter `dutkit-masquerade` положителен; sshd видит public address router,
   а не private host address.
3. Пробы bastion → private host:22/8765 не проходят и увеличивают
   `dutkit-deny-ingress`. Настоящий compute sshd одновременно доступен изнутри.

Gateway инициирует reverse MCP/API на bastion loopback:28765. Compute инициирует
reverse SSH на bastion loopback:2222 и local MCP/API на compute loopback:18765.
Workstation использует отдельный jump key к bastion и engineer key к compute;
проверяются host keys обоих hops. Local engineer на workstation+compute не
подключается SSH сам к себе. Gateway+compute используют непосредственно :8765;
bastion+gateway не создают reverse self-tunnel. Проверяется ровно один `dutkitd`
на gateway host, ни одного на других hosts; наружу на public fixture bridge
выставлен только SSH, все MCP/API/forward listeners — loopback.

Bastion machine accounts разделены: gatewaylink разрешён только remote :28765;
computelink — remote :2222 и local к точному MCP endpoint; jump — только local
к :2222. У всех MaxSessions 0, запрещены PTY/agent/X11/TUN/streamlocal.
Shell/exec/SFTP/PTY отказы подтверждены server-side `no more sessions`, а не
любой ошибкой клиента. Дополнительно проверяются посторонний DNS destination,
неразрешённый reverse port, remote port conflict, local port conflict там,
где есть local forward, и host-key mismatch обоих hops при наличии hops.
Engineer может получить PTY; обычные CLI/MCP commands выполняются без TTY.

Разрыв gateway reverse channel не уничтожает engineer/tmux channel или lease;
после явного восстановления конфликт группы остаётся BUSY. Независимо обрывается
и восстанавливается compute reverse channel: gateway reverse listener остаётся,
tmux переживает reconnect. В локальных placements ненужный hardware SSH channel
не создаётся ради искусственного теста. COLOC используют отдельную LAN fixture
или `network=none`, не объявляются NAT proof и не требуют NET_ADMIN.

## Границы безопасности

Build context содержит **только Dockerfile**. Бинарные файлы и private fixtures
передаются через `docker cp` после создания контейнеров. Нет host bind mounts,
Docker socket внутри контейнеров, устройств, published host ports,
`--privileged` или host network. NET_ADMIN добавлен **только** task-owned NAT
routers и private hosts для namespaced routing/nft; не bastion и не COLOC/LAN.
Runtime proxy-переменные очищены.
Все ресурсы имеют UUID prefix и label `org.dutkit.test=topology`; cleanup удаляет
только точные имена созданных данным объектом containers/networks, без prune.
Нет host SSH/systemd/firewall изменений и аппаратного I/O.

Ключи и bearer генерируются в private task-owned каталоге `/tmp/opencode`,
не входят в Git/build context и не печатаются. После cleanup удаляются точные
сгенерированные private keys/token/digest store; отчёт и публичные ключи остаются.
Команды имеют timeout; завершение runner из-за SIGKILL/потери питания может
оставить помеченные ресурсы и private directory — это не гарантированный cleanup.

## Доказательства и оставшиеся проверки

TDD RED: `python3 -B -m unittest discover -s tests/topology -p 'test_*.py'`
завершился ошибкой missing `run` module; checkpoint `9aaf2dc` содержит только
новые safety tests. NAT/COLOC extension также начинался с RED missing `matrix`
module, при сохранении 15 LAN tests GREEN. Текущий unit count см. ниже.
Они проверяют digest gate, узкий context/source allowlist, host-resource flags,
timeout/no retries, exact-name cleanup, private mode и fail-closed SSH profile.
Дополнительные regressions фиксируют readable ancestors, root ownership
authorized keys, credential redaction и пустой SSE priming event.
Code coverage не измерялся; unit PASS сам по себе не означает Docker LAN PASS.
Текущий `python3 -B -m unittest discover -s tests/topology -p 'test_*.py'`:
**25 tests PASS**, включая capability scoping, nft stdin regression, placements
и source/artifact allowlist для actual-client bundle.

Debian/OpenSSH image действительно собран из указанного digest. Первый prebuild:
`dutkit-topology:agent-prebuild-9aaf2dc`. **Actual bounded LAN PASS** получен с
замороженными копиями предоставленных parent-session debug binaries:

```sh
python3 -B tests/topology/run.py \
  --scenario lan \
  --dutkit /tmp/opencode/dutkit-topology-2_arrom_/dutkit \
  --dutkitd /tmp/opencode/dutkit-topology-2_arrom_/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

Финальный отчёт этого среза: `/tmp/opencode/dutkit-topology-kqxpc_6l/report.json`.
Image: `dutkit-topology:a63acecde43342c981f1731bc61045ad`,
ID `sha256:4d96109c89c7255fa87f817ab7681c1d40be580ae2846e7236cdbf98c613abdc`.
CLI SHA-256 `4c5c00930bbb169066d53c90a1a5bf4a9b9c21f5dcdff3b34876e262ca4fe994`;
daemon SHA-256 `73373a2a66e995d10809c6d5d2fc882031c8860eca7583acecfa7753186ad71b`.
OpenSSH packages `1:10.0p1-7+deb13u4`; Python `3.13.5-1`; iproute2 `6.15.0-1`;
nftables `1.1.3-1`; socat `1.8.0.3-1+deb13u1`; tmux `3.5a-3`.
Три case-группы (actual CLI/MCP, SSH negatives, disconnect/recovery) прошли;
точные созданные containers/network удалены (`cleanup: pass`). Отказ каждого
shell/exec/SFTP/PTY подтверждён увеличением server-side счётчика `no more sessions`,
а не произвольным ненулевым exit code. Реальные исходники параллельно
менялись, поэтому это доказательство указанных binaries, не будущего commit.
Parent-session должна повторить приёмку после окончательной сборки.

Первые запуски выявили ошибки fixture: 0711 ancestor не допускает используемый
продуктом O_RDONLY directory open; Docker engine сохранил foreign UID у
authorized_keys; protocol probe первоначально не учитывал пустой SSE priming
event и HTTP 202 при DELETE session. Исправлен harness, policy не ослаблялась.
При NAT extension первая проверка правильно отказала при отсутствующих nft
counters: Docker exec без `--interactive` не передавал rules через stdin.
Добавлены actual stdin forwarding и regression test; затем NAT прошёл с
положительными masquerade/ingress counters. Shared-bridge связность до этого
исправления не была принята как NAT PASS.

`python3 .agents/scripts/check.py`: **PASS** repository/docs, fmt, Clippy и
locked workspace tests во время matrix extension. Это проверка текущего рабочего
дерева, не финального commit и не hardware acceptance. GREEN commit не создавался.
`tests/docker/verify.py` после topology allowlist extension принадлежит parent;
дальнейшие его изменения этим срезом не выполняются.

| Матрица | Состояние harness |
|---|---|
| LAN-01 | Ограниченный actual product transport PASS для указанных binaries |
| NAT-01–03 | Actual bounded PASS: `/tmp/opencode/dutkit-topology-l9q_2ezs/report.json` |
| COLOC-01–03 | Actual bounded PASS: `/tmp/opencode/dutkit-topology-j1b_umx4/report.json` |

Все семь cases вместе прошли `--scenario all`:
`/tmp/opencode/dutkit-topology-vkkdp5en/report.json`; у каждого `cleanup: pass`.
Отдельный actual-client NAT run с `--clients` прошёл NAT-01/02/03:
`/tmp/opencode/dutkit-topology-an1w6wfz/report.json`. В каждом case настоящий
OpenCode **2.2.7** и Codex **0.172.0** завершили catalog + native `lab_health`
с `backend: mock` через соответствующие SSH/NAT forwards.
OpenCode ELF SHA-256 `0fcb4a3248b4485feea193ceba9ba233a812790abe679aa4221d4b0820bb06cb`;
Codex ELF SHA-256 `ad83b94c093f0cdd8176a6bc8005a461bdf23a759863e157d40f562b8a9d664d`.

**Финальная полная группа с actual clients: PASS**, 7 cases / 14 native client
completions, cleanup каждого case PASS:
`/tmp/opencode/dutkit-topology-4h2mzins/report.json`.

```sh
python3 -B tests/topology/run.py --scenario all --clients \
  --opencode /usr/bin/opencode --codex /opt/openai-codex/bin/codex \
  --dutkit /tmp/opencode/dutkit-topology-2_arrom_/dutkit \
  --dutkitd /tmp/opencode/dutkit-topology-2_arrom_/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 \
  --image sha256:4d96109c89c7255fa87f817ab7681c1d40be580ae2846e7236cdbf98c613abdc
```

Эта команда действительно выполнена с сохранёнными pre-final daemon/CLI copies.
Parent-session повторяет её с окончательной сборкой перед общим итогом;
старые бинарные hashes не являются доказательством будущего commit.

Не доказаны: все дополнительные failure criteria §2.4, client operations
кроме catalog/health через SSH/NAT, выполнение
сгенерированного product ReviewablePlan, active job uncertainty/TTL/recovery при разрыве,
revocation уже открытых SSH connections, agent/X11/TUN negatives как отдельные
wire-тесты, host lifecycle/systemd/idempotent setup/uninstall, реальные устройства
и другие архитектуры. Даже bounded matrix PASS не закрывает эти требования.
