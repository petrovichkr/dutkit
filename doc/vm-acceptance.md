# Debian 13: изолированная VM-приёмка mock gateway

## Generated COLOC-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-pjnm873n/report.json`: `phase=complete`. Три
Debian 13 VM с разными boot ID: bastion+gateway, compute и workstation.
Все QEMU остановлены, контейнер без сети и опубликованных портов удалён.

- Fixture побайтово установил один сгенерированный systemd unit на compute
  и два `sshd`-фрагмента на bastion. Compute направлял `127.0.0.1:28765`
  прямо к `127.0.0.1:18765` на bastion+gateway. На bastion был только reverse
  SSH на `127.0.0.1:28222`; reverse MCP listener `38765` отсутствовал.
- На публичном интерфейсе гостя bastion единственный TCP listener — SSH `22`.
  Fixture остановил штатный resolver с wildcard LLMNR: в стенде используются
  числовые адреса. Единственный процесс `dutkitd` работал на bastion+gateway;
  в compute и workstation процессов gateway не было.
- Workstation вошла на compute через сгенерированный SSH jump. В этой сессии
  CLI получил **11 MCP-инструментов и 1 объект inventory**. Оба машинных
  аккаунта получили отказ при открытии exec-канала (`255`).
- Через разрешённый туннель MCP вернул `401` без токена и с неверным токеном.
  Observer смог прочитать inventory, но его попытка взять аренду вернула
  `FORBIDDEN`. Оба гостевых NAT заблокировали прямой входящий SSH.

SHA-256 установленных файлов приведены в отчёте. Mock gateway запустил
fixture; продуктовый apply для COLOC-03 не выполнялся.

```sh
python3 -B tests/vm/harness.py --coloc-03 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Generated COLOC-02: PASS

Отчёт `/tmp/opencode/dutkit-vm-4kdf4qve/report.json`: `phase=complete`. Одна
Debian 13 VM совместила workstation, compute и gateway. QEMU остановлен,
контейнер без сети и опубликованных портов удалён.

- `setup --plan` выдал два шага: `gateway_runtime` и `agent_endpoint`.
  Оба привязаны к loopback. План не содержит SSH-шагов, SSH-ограничений или
  файлов для установки. В госте работал только fixture unit mock gateway;
  SSH-клиенты и listener для проброса на `28765` отсутствовали. Служебный
  QEMU SSH использовался для запуска проверки.
- CLI на `127.0.0.1:18765` вернул `mock`, **11 MCP-инструментов** и **1 объект
  inventory**. MCP `initialize` без токена и с неверным токеном вернул `401`
  без создания MCP-сессии.
- Observer видел inventory, но не мог взять аренду (`FORBIDDEN`). Второй
  tester получил `BUSY` при попытке взять занятое устройство и `FORBIDDEN`
  при попытке освободить чужую аренду. Владелец продлил и освободил аренду.
  Продление просроченной 15-секундной аренды вернуло `LEASE_EXPIRED`;
  после освобождения и после истечения срока устройство можно было взять снова.

Fixture запустил mock gateway на endpoint из плана; продуктовый apply
не выполнялся.

```sh
python3 -B tests/vm/harness.py --coloc-02 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Generated COLOC-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-mzgn9ec3/report.json`: `phase=complete`. Три
Debian 13 VM с разными boot ID: compute+gateway, workstation и bastion.
Все QEMU остановлены, networkless-контейнер без опубликованных портов удалён.

- Fixture побайтово установил один сгенерированный systemd unit на
  compute+gateway и два сгенерированных `sshd`-фрагмента на bastion.
  Unit открывает только reverse SSH `127.0.0.1:28222` на bastion.
  План агента указывает на локальный `127.0.0.1:18765`; SSH local forward
  отсутствует, порты `28765` на compute и `38765` на bastion не слушаются.
- Локальный CLI вернул `mock` и **11 MCP-инструментов**. Отдельная workstation
  выполнила сгенерированный SSH jump на compute и из инженерской сессии
  (UID `10004`) получила **11 MCP-инструментов и 1 объект inventory**.
  Оба forwarding-аккаунта получили отказ в открытии exec-канала (`255`).
- После остановки unit reverse listener исчез, а локальный CLI снова получил
  **11 MCP-инструментов** с того же loopback endpoint. Оба гостевых NAT
  заблокировали прямой входящий SSH.

SHA-256 установленных файлов приведены в отчёте. Mock gateway запущен
тестовым fixture; продуктовый apply для COLOC-01 не выполнялся.

```sh
python3 -B tests/vm/harness.py --coloc-01 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Generated NAT-03: PASS

Gateway, compute, workstation и bastion работают в четырёх отдельных VM.
У каждой private VM свой NAT в отдельном network namespace внутри bastion.
Проверка вызывает CLI на compute из инженерской SSH-сессии с workstation:
оба канала должны работать одновременно. Сгенерированные unit-файлы и
SSH-политики устанавливает fixture.

Отчёт `/tmp/opencode/dutkit-vm-4u564tns/report.json`: `phase=complete`. У всех
четырёх Debian 13 VM разные boot ID. Все QEMU остановлены, контейнер без
сети и опубликованных портов удалён. Для четырёх QEMU лимит контейнера —
5 ГиБ без swap, для остальных сценариев — прежние 3 ГиБ.

- Fixture побайтово установил два unit из `setup --plan` и три
  `sshd`-фрагмента на bastion. Оба reverse listeners (`38765` для MCP/API
  и `28222` для SSH) остались на loopback. `status` на compute вернул `mock`.
- Отдельная workstation выполнила сгенерированный SSH jump на compute.
  CLI внутри инженерской сессии (UID `10005`) получил **11 MCP-инструментов**
  и **1 объект inventory** через compute → bastion → gateway.
- Gateway, compute и workstation jump получили отказ в открытии exec-канала
  после аутентификации (`255`, пустой stdout). Все три NAT зарегистрировали
  по два исходящих SSH-соединения и заблокировали по одной попытке прямого
  входящего SSH.

SHA-256 установленных файлов в отчёте. Прогон проверяет сгенерированный
транспорт после установки fixture; продуктовый NAT apply и сценарии сбоев
§2.4 в исходный прогон не входили.

### Обрыв и восстановление gateway-туннеля: PASS

Повторный `--nat-03` с проверкой отказа завершился `phase=complete`:
`/tmp/opencode/dutkit-vm-frb2vw03/report.json`, поле `gateway_tunnel_outage`.
Все три вызова `dutkit connect` выполнены в одном SSH-соединении с тем же
PID инженерского shell на compute:

| Состояние gateway unit | MCP listener на bastion | `dutkit connect` |
|---|---|---|
| До остановки | Доступен | Exit `0`, 11 MCP-инструментов |
| После `systemctl stop` | Отсутствует | Exit `5`, пустой stdout |
| После `systemctl start` | Восстановлен | Exit `0`, 11 MCP-инструментов |

Reverse SSH listener оставался на `127.0.0.1:28222`; mock daemon сохранил
тот же PID и отвечал на локальный `health`. Все четыре QEMU остановлены,
контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Обрыв SSH workstation и восстановление tmux: PASS

Отчёт `/tmp/opencode/dutkit-vm-uc15nckt/report.json`: `phase=complete`,
`generated_nat_03.engineer.engineer_jump_outage`. На bastion закрыто ровно
одно установленное TCP-соединение: от NAT-адреса workstation к SSH `22`.
Оба loopback reverse listeners остались, первый инженерский SSH завершился
с кодом `255`.

Пока клиент tmux был отсоединён, `dutkit connect` на compute по-прежнему
получал **11 MCP-инструментов**. Workstation подключилась через тот же
сгенерированный jump; новый клиент tmux присоединился к прежней сессии.
PID панели и метка, установленная до обрыва, сохранились. `tmux 3.5a`
установлен тестовым fixture из проверенного офлайн-набора. Все QEMU
остановлены, контейнер удалён. Этот режим проверяет отказ инженерского
канала отдельно от отказа gateway-туннеля.

```sh
python3 -B tests/vm/harness.py --nat-03 --engineer-outage \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Несовпадение ключа bastion в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-se9fdnqx/report.json`: `phase=complete`,
`generated_nat_03.compute.bastion_host_key_mismatch`. Fixture подставил другой
валидный Ed25519 host key для адреса bastion в `known_hosts` на compute.
Ключ SSH-сервера bastion не менялся.

При запуске неизменённого сгенерированного compute unit журнал OpenSSH
содержал `REMOTE HOST IDENTIFICATION HAS CHANGED!` и
`Host key verification failed`. Локальный forward `28765` не открылся,
`dutkit connect` вернул `5`, подставленная запись не была заменена автоматически.
После побайтового восстановления исходного `known_hosts` и запуска того же
unit `dutkit connect` снова получил **11 MCP-инструментов**, как до отказа.
Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --host-key-mismatch \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Конфликт локального порта в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-hq4karjz/report.json`, поле
`generated_nat_03.compute.local_port_conflict`: `phase=complete`. После
остановки compute unit отдельный непривилегированный процесс занял
`127.0.0.1:28765`. При запуске того же unit OpenSSH завершился с кодом `255`;
журнал содержал `Address already in use` и `Could not request local forwarding`.
До и после отказа порт принадлежал одному и тому же процессу, который отвечал
контрольным маркером.

Fixture остановил unit перед освобождением порта, чтобы исключить гонку с
автоперезапуском. После освобождения тот же unit запустился без изменений,
а `dutkit connect` снова получил **11 MCP-инструментов**. Все четыре QEMU
остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --local-port-conflict \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Неподходящий клиентский ключ в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-x1wwoq1c/report.json`, поле
`generated_nat_03.compute.wrong_client_key`: `phase=complete`. Fixture
создал новый Ed25519-ключ внутри compute и временно подставил его на место
штатного машинного ключа. `authorized_keys` на bastion, закреплённый ключ
сервера и сгенерированный systemd unit не менялись.

OpenSSH вернул `Permission denied (publickey)` и завершился с кодом `255`.
Локальный проброс `127.0.0.1:28765` не открылся, `dutkit connect` вернул `5`.
После возврата исходного файла ключа и запуска того же unit CLI снова получил
**11 MCP-инструментов**. Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --wrong-client-key \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Ограничения SFTP и пробросов в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-rhbw3sy4/report.json`, поле
`generated_nat_03.bastion.forwarding_policy`: `phase=complete`. Для каждого
из трёх forwarding-аккаунтов (gateway, compute и workstation jump)
проверены те же ключи и закреплённый ключ bastion, что в сгенерированном плане.

| Запрос к bastion | Результат для каждого аккаунта |
|---|---|
| Подсистема SFTP | Отказ в открытии session-канала, exit `255` |
| Direct TCP к `127.0.0.1:22` | `administratively prohibited`, exit `255` |
| Reverse listener `127.0.0.1:38866` | `remote port forwarding failed`, exit `255` |

Несогласованный listener не появился. Разрешённые reverse listeners
`38765` и `28222` остались на loopback. После отрицательных проверок
workstation вошла через штатный jump, а CLI в инженерской сессии получил
**11 MCP-инструментов и 1 объект inventory**. Все четыре QEMU остановлены,
контейнер удалён. Проверки PTY, agent/X11/TUN и отзыв ключей не входят в этот прогон.

```sh
python3 -B tests/vm/harness.py --nat-03 --forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Отзыв ключа compute в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-8_1rnxr_/report.json`, поле
`generated_nat_03.compute.key_revocation`: `phase=complete`. Fixture временно
удалил единственную запись `authorized_keys` аккаунта compute на bastion.
Новое соединение с тем же машинным ключом вернуло
`Permission denied (publickey)` и exit `255`; по уже открытому туннелю
`dutkit connect` по-прежнему получил **11 MCP-инструментов**.

Затем fixture отдельно закрыл единственное установленное TCP-соединение
compute → bastion. Автоподключение unit было отвергнуто, reverse SSH
на bastion исчез, а локальный `dutkit connect` на compute вернул `5`.
Reverse listener от gateway остался активен. После возврата исходного
`authorized_keys` и перезапуска неизменённого unit восстановились
**11 MCP-инструментов** и инженерский SSH. Все четыре QEMU остановлены,
контейнер удалён. Проверен отзыв ключа compute; другие ключи не отзывались.

```sh
python3 -B tests/vm/harness.py --nat-03 --compute-key-revocation \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Отзыв ключа gateway в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-9fon2bgt/report.json`, поле
`generated_nat_03.gateway.key_revocation`: `phase=complete`. После удаления
записи gateway из `authorized_keys` на bastion новый SSH получил отказ
`Permission denied (publickey)` и код `255`. Через действующий gateway-туннель
та же инженерская SSH-сессия всё ещё получала **11 MCP-инструментов**.

Fixture отдельно закрыл единственное TCP-соединение gateway → bastion.
Автоподключение unit было отвергнуто, reverse MCP listener исчез, а
`dutkit connect` в живой инженерской сессии вернул `5`. Reverse SSH остался
доступен. После возврата исходного файла и перезапуска gateway unit
тот же инженерский shell снова получил **11 MCP-инструментов**.
PID mock daemon не менялся. Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --gateway-key-revocation \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Отзыв ключа workstation jump в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-_bdx33ix/report.json`, поле
`generated_nat_03.engineer.jump_key_revocation`: `phase=complete`. Fixture
временно удалил `authorized_keys` аккаунта `workstation_forward` на bastion.
Новый SSH-вход через jump получил `Permission denied (publickey)` и код
`255`, а тот же уже открытый shell на compute получил **11 MCP-инструментов**.

Fixture отдельно закрыл единственное TCP-соединение workstation → bastion.
Исходный SSH завершился с кодом `255`, новый вход всё ещё отклонялся,
оба reverse listeners остались активны. На compute напрямую `dutkit connect`
вернул **11 MCP-инструментов**. После возврата исходного `authorized_keys`
новый инженерский SSH через сгенерированный jump получил **11 инструментов
и 1 объект inventory** без перезапуска транспортных unit.
Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --workstation-key-revocation \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Отзыв инженерского ключа на compute в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-1paax2sn/report.json`, поле
`generated_nat_03.engineer.compute_key_revocation`: `phase=complete`. Fixture
временно удалил `authorized_keys` инженера на compute. Новый SSH через
рабочий bastion дошёл до compute, где получил `Permission denied (publickey)`
и код `255`. Уже открытый инженерский shell остался тем же и получил
**11 MCP-инструментов**.

Fixture отдельно закрыл единственное loopback TCP-соединение к `sshd`
на compute, принадлежавшее этой сессии. Клиент завершился с кодом `255`,
новый вход ещё отклонялся. Оба reverse listeners на bastion остались доступны,
а `dutkit connect` на compute по-прежнему получил **11 MCP-инструментов**.
После возврата исходного `authorized_keys` новый инженерский SSH получил
**11 инструментов и 1 объект inventory** без перезапуска туннелей.
Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --engineer-key-revocation \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Политика PTY в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-im669iq0/report.json`, поле
`generated_nat_03.bastion.pty_policy`: `phase=complete`. Эффективная
конфигурация `sshd -T -C` показала `PermitTTY no` и `MaxSessions 0`
для gateway, compute и workstation jump. Для каждого аккаунта реальный
`ssh -tt … tty` вернул `255`: bastion отказал в открытии session-канала
ещё до выделения PTY.

Инженер через сгенерированный jump получил на compute терминал
`/dev/pts/…`; stdin, stdout и stderr были подключены к PTY. В той же
сессии CLI получил **11 MCP-инструментов и 1 объект inventory**.
Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --pty-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет agent forwarding в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-igzkinbu/report.json`, поле
`generated_nat_03.bastion.agent_forwarding_policy`: `phase=complete`.
Для gateway, compute и workstation jump эффективная конфигурация bastion
показала `AllowAgentForwarding no` и `MaxSessions 0`. В каждом госте fixture
запустил отдельный `ssh-agent` с тестовым ключом и через `ssh -G` подтвердил,
что клиент настроен пробрасывать именно этот сокет. Все три реальные
попытки вернули `255`: bastion отказал в открытии session-канала до
отдельного запроса agent forwarding.

После отказов штатный инженерский SSH через сгенерированный jump работал,
а CLI в этой сессии получил **11 MCP-инструментов и 1 объект inventory**.
Оба разрешённых reverse listeners остались на loopback. Все четыре QEMU
остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --agent-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет X11 forwarding в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-jinx9n8o/report.json`, поле
`generated_nat_03.bastion.x11_forwarding_policy`: `phase=complete`.
Для gateway, compute и workstation jump эффективная конфигурация bastion
показала `X11Forwarding no` и `MaxSessions 0`. Для каждой попытки `ssh -G`
подтвердил, что `-X` включил X11 forwarding на клиенте с тестовым `DISPLAY`
внутри VM. Все три попытки вернули `255`: bastion отказал в открытии
session-канала до отдельного X11-запроса. Тестовые loopback listeners
не получили подключений; графическая сессия хоста не использовалась.

После отказов штатный инженерский SSH через сгенерированный jump работал,
а CLI в этой сессии получил **11 MCP-инструментов и 1 объект inventory**.
Оба разрешённых reverse listeners остались на loopback. Все четыре QEMU
остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --x11-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет TUN forwarding в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-woa81ra7/report.json`, поле
`generated_nat_03.bastion.tun_forwarding_policy`: `phase=complete`.
Для gateway, compute и workstation jump `sshd -T -C` подтвердил
`PermitTunnel no`. Каждый клиент открыл собственный временный `tun62`
без адресов и маршрутов, но получил от bastion
`Server has rejected tunnel device forwarding` и завершился с кодом `255`.
На bastion тестовый интерфейс не появился. Временные интерфейсы клиентов
удалены в гостях.

После отказов штатный инженер вошёл на compute через сгенерированный jump.
CLI в этой сессии получил **11 MCP-инструментов и 1 объект inventory**.
Оба разрешённых reverse listeners остались на loopback. Все четыре QEMU
остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --tun-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Конфликт аренды и TTL через MCP в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-hdwm6280/report.json`, поле
`generated_nat_03.compute.mcp_lease_ttl`: `phase=complete`. Два тестовых
пользователя с разными bearer-токенами открыли независимые MCP-сессии
через сгенерированный туннель compute → bastion → gateway.

1. Первый `lab_acquire` выдал аренду на 15 секунд.
2. Пока аренда действовала, второй пользователь получил `BUSY` от `lab_acquire`.
3. Первую аренду заранее не освобождали. После TTL её продление вернуло
   `LEASE_EXPIRED`, а второй пользователь получил аренду той же группы
   с новым ID и освободил её.

Все операции были MCP `tools/call`. Токены и ID сессий и аренд не
попали в отчёт. Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --mcp-lease-ttl \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Аренда через MCP после перезапуска gateway в NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-nef7a3x9/report.json`, поле
`generated_nat_03.compute.mcp_lease_restart`: `phase=complete`. Клиент через
сгенерированный туннель получил аренду на 120 секунд. Аренду не освободили,
MCP-сессию намеренно не закрыли перед `systemctl restart` mock gateway.

PID демона сменился, inode runtime SQLite остался тем же. PID обоих
SSH unit не менялись, оба reverse listeners остались доступны. В новой
MCP-сессии `lab_renew` вернул `LEASE_EXPIRED` **до исходного срока аренды**.
Затем `lab_acquire` выдал новый ID для той же группы, и клиент освободил
новую аренду через `lab_release`. Все операции с арендой были MCP
`tools/call`. Все четыре QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --mcp-lease-restart \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Аутентификация MCP и HTTP API через туннель NAT-03: PASS

Отчёт `/tmp/opencode/dutkit-vm-_nqpth_b/report.json`, поле
`generated_nat_03.compute.tunnel_auth`: `phase=complete`. Все запросы
отправлены с compute на `127.0.0.1:28765` через рабочий сгенерированный
SSH-туннель к mock gateway.

| Учётные данные | HTTP `GET /api/v1/health` | MCP `initialize` |
|---|---|---|
| Нет токена | `401 UNAUTHORIZED` | `401`, сессия не создана |
| Неверный токен | `401 UNAUTHORIZED` | `401`, сессия не создана |
| Действительный токен | `200`, backend `mock` | `200`, `lab_health` вернул `mock` |

Токены и ID MCP-сессии не экспортировались. Все четыре QEMU остановлены,
контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-03 --tunnel-auth \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Generated NAT-02: PASS

NAT-02 использует те же два независимых NAT, что NAT-01, но workstation
совмещён с compute. Сценарий проверяет CLI/MCP локально на compute и
отсутствие сгенерированного reverse SSH для инженера.

Отчёт `/tmp/opencode/dutkit-vm-pf25omvc/report.json`: `phase=complete`. Три
Debian 13 VM с разными boot ID загрузились за **70.77 с** (bastion),
**75.43 с** (gateway) и **80.40 с** (workstation+compute). Все QEMU остановлены,
контейнер удалён.

- Fixture установил и запустил два точных unit из `setup --plan` и установил
  два точных `sshd`-фрагмента на bastion. Gateway создал reverse MCP/API на
  `127.0.0.1:38765`, compute — только local forward на `127.0.0.1:28765`.
  Compute policy: `AllowTcpForwarding local`, `PermitListen none`; порт
  reverse SSH `28222` на bastion не слушался. Jump-ключ не создавался.
- В локальной сессии workstation+compute `status` вернул `mock`,
  `connect` получил **11 MCP-инструментов**, `devices list` — **1 объект**.
  Машинные gateway и compute ключи прошли аутентификацию на bastion,
  но получили отказ при открытии exec-канала (`255`, пустой stdout).
- Bastion увидел трансляцию отдельных private SSH-соединений в
  `192.0.2.11` и `192.0.2.12`. У обоих NAT счётчики allowed SSH, source NAT
  и dropped ingress — по `1`; прямой SSH с публичной стороны заблокирован.

Хеши установленных файлов в отчёте. Прогон проверяет сгенерированный транспорт
после установки fixture; продуктового NAT apply здесь нет.

```sh
python3 -B tests/vm/harness.py --nat-02 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Generated NAT-01: PASS

Сценарий использует отдельные VM для gateway+workstation, compute и bastion.
На bastion два network namespace маршрутизируют независимые private сети.
Оба маршрутизатора выпускают новые соединения только к SSH bastion и
отбрасывают новые соединения с публичной стороны к private hosts. Служебные
QEMU-пробросы отделены от проверяемых SSH-каналов.

```sh
python3 -B tests/vm/harness.py --nat-01 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

Fixture устанавливает generated unit-файлы и `sshd`-фрагменты без изменения их
байтов; `setup --apply` для NAT не вызывается.

Отчёт `/tmp/opencode/dutkit-vm-2t7x7ier/report.json`: `phase=complete`. Три
Debian 13 VM с разными boot ID загрузились за **72.66 с** (bastion),
**76.87 с** (gateway+workstation) и **81.60 с** (compute); все QEMU остановлены,
контейнер удалён. Tools image
`sha256:8ef81878557870c5f8bb965a5903a74ba0fa2a3581d3a6069e9b445b7b5cb181`.

- Bastion увидел реальные SSH peers `192.0.2.11` и `192.0.2.12` после
  маскарадинга private адресов `10.71.1.2` и `10.71.2.2`. На каждом router
  счётчики `allowed-ssh`, `source-nat` и `blocked-ingress` были `1`.
  Для отрицательной проверки bastion имел маршруты к обоим private hosts;
  прямые входящие попытки SSH не прошли через nftables.
- Два exact-generated systemd unit запущены. На bastion оба reverse listeners
  (`38765` для MCP/API и `28222` для SSH) остались на loopback. `status` на
  compute вернул `mock`, `connect` подтвердил MCP через local forward.
- Инженер на gateway+workstation использовал generated jump к loopback
  reverse SSH на bastion, вошёл на compute под UID `10005` и из этой сессии
  получил **11 MCP-инструментов** и **1 объект inventory**.
- Все три forwarding-аккаунта bastion (gateway, compute и workstation jump)
  аутентифицировались, но получили отказ при открытии exec-канала: exit `255`,
  stdout пуст.

Два бинарника имеют те же SHA-256, что в связанных LAN-прогонах ниже.
Хеши обоих запущенных unit и трёх установленных `sshd`-фрагментов приведены
в `generated_nat_01` отчёта. Это проверка двух каналов generated NAT-01;
все сценарии сбоев §2.4, NAT-02/03 и COLOC здесь не выполнялись.

### Конфликт аренды и TTL через MCP в NAT-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-6t7x9jr5/report.json`, поле
`generated_nat_01.compute.mcp_lease_ttl`: `phase=complete`. Два тестовых
пользователя с разными токенами открыли независимые MCP-сессии на compute
через штатный local forward и reverse forward на bastion.

Первый пользователь получил аренду на 15 секунд и не освобождал её досрочно.
Второй получил `BUSY`. После TTL попытка продления вернула `LEASE_EXPIRED`,
а второй пользователь получил новый ID аренды той же группы и освободил её.
Все операции с арендой прошли через MCP `tools/call`. SSH unit-файлы
установил fixture. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-01 --mcp-lease-ttl \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Аренда через MCP после перезапуска gateway в NAT-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-ww169xpf/report.json`, поле
`generated_nat_01.compute.mcp_lease_restart`: `phase=complete`. Клиент получил
аренду на 120 секунд через штатный local forward на compute и reverse forward
на bastion. Перед перезапуском mock-демона аренду и MCP-сессию не закрывали.

PID демона сменился, inode runtime SQLite сохранился. PID обоих SSH unit
не изменились, оба reverse listener на bastion остались доступны на loopback.
В новой MCP-сессии `lab_renew` вернул `LEASE_EXPIRED` до исходного срока
аренды. `lab_acquire` выдал новый ID для той же группы, после чего клиент
освободил аренду. SSH unit-файлы установил fixture. Все три QEMU остановлены,
контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-01 --mcp-lease-restart \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Аутентификация MCP и HTTP API через туннель NAT-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-8c75i02w/report.json`, поле
`generated_nat_01.compute.tunnel_auth`: `phase=complete`. Клиент на compute
обращался к `127.0.0.1:28765` через штатный local forward и reverse forward
на bastion. SSH unit-файлы установил fixture.

| Токен | HTTP `GET /api/v1/health` | MCP `initialize` |
|---|---|---|
| Отсутствует | `401` | `401`, сессия не создана |
| Неверный | `401` | `401`, сессия не создана |
| Действительный | `200`, backend `mock` | `200`, `tools/call lab_health` вернул backend `mock` |

Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-01 --tunnel-auth \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Обрыв и восстановление gateway-туннеля в NAT-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-k3uzf6_p/report.json`, поле
`generated_nat_01.gateway_tunnel_outage`: `phase=complete`. Fixture остановил
только SSH unit gateway → bastion. Инженер, вошедший с gateway+workstation
на compute через bastion, выполнил три вызова `dutkit connect` в одном
SSH-соединении с неизменным PID удалённого shell.

| Состояние gateway SSH unit | Reverse MCP listener на bastion | `dutkit connect` |
|---|---|---|
| До остановки | Доступен | Exit `0`, 11 MCP-инструментов |
| После остановки | Отсутствует | Exit `5`, пустой stdout |
| После запуска | Восстановлен | Exit `0`, 11 MCP-инструментов |

Reverse SSH listener для инженерского входа оставался доступен, PID mock
gateway не изменился. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-01 --gateway-outage \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Обрыв инженерского SSH и восстановление tmux в NAT-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-9qzz5b2k/report.json`, поле
`generated_nat_01.engineer.engineer_jump_outage`: `phase=complete`. Инженер
вошёл на compute с gateway+workstation через bastion. Туннель gateway и
инженерский jump используют один NAT-адрес. Fixture сравнил список TCP-соединений
на bastion до и после входа и закрыл только новое соединение по его порту.
Исходный сокет gateway и оба обратных проброса сохранились.

Прежний SSH-клиент вернул `255`. Пока инженер был отключён, `dutkit connect`
на compute получил **11 MCP-инструментов**. После повторного входа новый клиент
`tmux 3.5a` подключился к той же сессии: PID панели и контрольная метка
сохранились. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --nat-01 --engineer-outage \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Three-guest LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-w07ltrop/report.json`: `--lan-01`, phase `complete`.
Три Debian 13 x86_64 VM с разными boot ID, отдельными overlays и systemd
`257.13-1~deb13u1` загрузились за **72.23 с** (gateway), **76.79 с** (compute) и
**81.21 с** (workstation). Все QEMU остановлены, контейнер удалён.

- У каждого гостя отдельная LAN NIC. Gateway QEMU объединяет три NIC через
  Ethernet hub и две TCP-сессии на loopback контейнера `--network=none`.
  Служебные SSH-пробросы использовались для подготовки fixture и запуска
  проверочного сценария в workstation; два проверяемых SSH-плеча шли по LAN.
- На workstation создан отдельный инженерный ключ; на compute передан только
  его public key. Workstation исполнил argv из `setup --plan --host workstation`
  с закреплённым compute host key. Серверный `SSH_CONNECTION` подтвердил
  `192.0.2.30 → 192.0.2.20:22`, а `id -u` — engineer UID `10003`.
- В этой SSH-сессии `dutkit connect` получил **11 MCP-инструментов**, а
  `devices list` — **1 объект inventory** через tunnel compute →
  `192.0.2.10:22`. Unit на compute установлен продуктовым `setup --apply`;
  он побайтово совпал с offline plan. Машинный SSH exec отклонён с exit `255`.
- После ручного останова и повторного `setup --apply` с результатом no-op
  workstation всё ещё входил через тот же LAN SSH, но `dutkit connect` вернул
  `5`. Gateway оставался здоровым с тем же PID.

Два бинарника и compute unit имеют те же SHA-256, что в двухгостевом прогоне
ниже. Tools image:
`sha256:b9bdea6953739c6ce6d9350c113f4c6b7a8657e332e636b40997dc28370134fe`.
Gateway и accounts подготовлены fixture, который установил сгенерированный
gateway `sshd` fragment. Продуктовое provisioning gateway и исполнение
generated NAT/co-location plans не входят в этот прогон.

```sh
python3 -B tests/vm/harness.py --lan-01 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет reverse forwarding в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-61ck2vwm/report.json`, поле
`three_guest_lan_01.gateway.reverse_forwarding_policy`: `phase=complete`.
Для машинного аккаунта compute эффективная конфигурация gateway
показала `AllowTcpForwarding local`, `PermitOpen 127.0.0.1:18765` и
`PermitListen none`. Compute запросил reverse listener `127.0.0.1:38866`
с ключом и pin из сгенерированного плана. Получен
`remote port forwarding failed` с кодом `255`; listener не появился.

Штатный compute unit, установленный через `setup --apply`, сохранил PID.
CLI на compute и в инженерской сессии с workstation получил
**11 MCP-инструментов** через разрешённый local forward. Все три QEMU
остановлены, контейнер удалён. Ранее проверенный ручной останов и
повторный apply в этом режиме не повторяются.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-reverse-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Несовпадение ключа gateway в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-sorsux9y/report.json`, поле
`three_guest_lan_01.compute.gateway_host_key_mismatch`: `phase=complete`.
Для compute unit, установленного штатным `setup --apply`, fixture подставил
другой валидный Ed25519-ключ в `known_hosts`. Ключ SSH-сервера gateway
не менялся. OpenSSH зафиксировал `Host key verification failed`, local
forward не открылся, а `dutkit connect` вернул `5`. Подставленная запись
не перезаписалась автоматически.

После побайтового возврата исходной записи и запуска того же unit CLI
на compute и в инженерской сессии с workstation получил
**11 MCP-инструментов**. Unit и манифест установки остались неизменны;
mock gateway сохранил прежний PID. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-host-key-mismatch \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Неавторизованный клиентский ключ в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-xyi91i1p/report.json`, поле
`three_guest_lan_01.compute.wrong_client_key`: `phase=complete`. Fixture
создал новый Ed25519-ключ только на compute и временно заменил файл штатного
ключа, указанного в unit, установленном через `setup --apply`. Gateway
отклонил аутентификацию (`Permission denied (publickey)`, exit `255`).
Local forward не открылся, `dutkit connect` вернул `5`.

После возврата исходного файла ключа и запуска того же unit CLI на compute
и в инженерской сессии с workstation получил **11 MCP-инструментов**.
Unit, манифест установки и `known_hosts` остались прежними, как и PID
mock gateway. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-wrong-client-key \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Конфликт локального порта в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-kw0d0cox/report.json`, поле
`three_guest_lan_01.compute.local_port_conflict`: `phase=complete`. После
остановки compute unit, установленного штатным `setup --apply`, отдельный
непривилегированный процесс занял `127.0.0.1:28765`. При запуске того же
unit OpenSSH завершился с кодом `255`, а журнал показал
`Address already in use` и `Could not request local forwarding`. До и после отказа тот же
PID владел портом и отвечал контрольным маркером.

После освобождения порта тот же unit запустился без изменений. CLI на
compute и в инженерской сессии с workstation получил **11 MCP-инструментов**.
Манифест установки и PID mock gateway не изменились. Все три QEMU
остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-local-port-conflict \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Аутентификация MCP и HTTP API через туннель LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-lkiacooq/report.json`, поле
`three_guest_lan_01.compute.tunnel_auth`: `phase=complete`. Compute отправил
запросы через `127.0.0.1:28765` по SSH-пробросу, установленному штатным
`setup --apply`.

| Учётные данные | HTTP `GET /api/v1/health` | MCP `initialize` |
|---|---|---|
| Нет токена | `401 UNAUTHORIZED` | `401`, сессия не создана |
| Неверный токен | `401 UNAUTHORIZED` | `401`, сессия не создана |
| Действительный токен | `200`, backend `mock` | `200`, `lab_health` вернул `mock` |

После проверок инженерский SSH с workstation также получил
**11 MCP-инструментов** через тот же проброс. Токены и ID MCP-сессии не
экспортировались. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-tunnel-auth \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Обрыв инженерского SSH и восстановление tmux в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-dggncv1s/report.json`, поле
`three_guest_lan_01.workstation.engineer_outage`: `phase=complete`. Compute
закрыл ровно одно TCP-соединение `192.0.2.30 → 192.0.2.20:22`. Исходный
SSH-клиент вернул `255`; PID установленного compute→gateway unit не изменился.
Пока инженер был отключён, локальный `dutkit connect` на compute по-прежнему
получал **11 MCP-инструментов**.

Workstation вошла повторно с тем же сгенерированным SSH-шагом. Новый клиент
`tmux 3.5a` присоединился к прежней сессии: PID панели и метка, заданная
до обрыва, сохранились. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-engineer-outage \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Обрыв и восстановление MCP-туннеля в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-k_93qp_b/report.json`, поле
`three_guest_lan_01.compute.transport_outage`: `phase=complete`. Fixture
остановил только compute→gateway unit, установленный `setup --apply`.
Все три вызова `dutkit connect` прошли в одном инженерском SSH-соединении
с неизменным PID удалённого shell на compute.

| Состояние unit | Local forward `127.0.0.1:28765` | `dutkit connect` |
|---|---|---|
| До остановки | Доступен | Exit `0`, 11 MCP-инструментов |
| После `systemctl stop` | Отсутствует | Exit `5`, пустой stdout |
| После `systemctl start` | Восстановлен | Exit `0`, 11 MCP-инструментов |

Mock gateway остался здоровым с прежним PID. Все три QEMU остановлены,
контейнер удалён. Ранее проверенный повторный apply после ручной остановки
в этом режиме не повторяется.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-transport-outage \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет SFTP в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-7f7ncn9m/report.json`, поле
`three_guest_lan_01.gateway.sftp_policy`: `phase=complete`. Подсистема SFTP
на gateway настроена, а эффективное правило для машинного аккаунта compute
задаёт `MaxSessions 0`. Запрос `ssh -s … sftp` с машинным ключом и pin из
сгенерированного плана вернул `255`: gateway отклонил session-канал до
запуска подсистемы.

PID установленного SSH unit не изменился. После отказа CLI на compute и
в инженерской сессии с workstation получил **11 MCP-инструментов** через
штатный local forward. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-sftp-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Политика PTY в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-j7pu8qkb/report.json`, поле
`three_guest_lan_01.gateway.pty_policy`: `phase=complete`. Для машинного
аккаунта compute эффективная конфигурация gateway показала `PermitTTY no`
и `MaxSessions 0`. Вызов `ssh -tt … tty` с машинным ключом вернул `255`:
gateway отказал в открытии session-канала до выделения PTY.

Workstation вошла на compute по сгенерированному SSH-шагу и получила
терминал `/dev/pts/…` на stdin, stdout и stderr. В той же сессии CLI
получил **11 MCP-инструментов и 1 объект inventory** через установленный
local forward. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-pty-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет agent forwarding в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-ka139_ov/report.json`, поле
`three_guest_lan_01.gateway.agent_forwarding_policy`: `phase=complete`.
Для машинного аккаунта compute эффективная конфигурация gateway
показала `AllowAgentForwarding no` и `MaxSessions 0`. В госте compute
fixture запустил временный `ssh-agent` с тестовым ключом, а `ssh -G`
подтвердил выбор его сокета для проброса. Попытка вернула `255`: gateway
отклонил session-канал до отдельного запроса agent forwarding.

PID установленного SSH unit не изменился. После отказа CLI на compute
и в инженерской сессии с workstation получил **11 MCP-инструментов**
через штатный local forward. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-agent-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет X11 forwarding в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-1rpojgys/report.json`, поле
`three_guest_lan_01.gateway.x11_forwarding_policy`: `phase=complete`.
Для машинного аккаунта compute эффективная конфигурация gateway
показала `X11Forwarding no` и `MaxSessions 0`. В госте compute `ssh -G`
подтвердил, что `-X` включил X11 forwarding с тестовым `DISPLAY`.
Вызов вернул `255`: gateway отказал в открытии session-канала до
отдельного X11-запроса. Тестовый loopback listener не получил подключения.

PID установленного SSH unit не изменился. После отказа CLI на compute
и в инженерской сессии с workstation получил **11 MCP-инструментов**
через штатный local forward. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-x11-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет TUN forwarding в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-_0i3u8hl/report.json`, поле
`three_guest_lan_01.gateway.tun_forwarding_policy`: `phase=complete`.
Для машинного аккаунта compute эффективная конфигурация gateway
показала `PermitTunnel no`. Клиент открыл временный `tun62` в compute
без адресов и маршрутов, получил от gateway
`Server has rejected tunnel device forwarding` и завершился с кодом `255`.
На gateway тестовый интерфейс не появился. Временный TUN на compute удалён.

PID установленного SSH unit не изменился. После отказа CLI на compute
и в инженерской сессии с workstation получил **11 MCP-инструментов**
через штатный local forward. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-tun-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Конфликт аренды и TTL через MCP в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-2bsvr9fm/report.json`, поле
`three_guest_lan_01.compute.mcp_lease_ttl`: `phase=complete`. Два тестовых
пользователя с разными токенами открыли независимые MCP-сессии через
штатный SSH-проброс, установленный `setup --apply`.

Первый `lab_acquire` выдал аренду на 15 секунд. Второй пользователь
получил `BUSY`, пока аренда действовала. Её заранее не освобождали;
после TTL продление вернуло `LEASE_EXPIRED`, а второй пользователь
получил и освободил новую аренду той же группы. Все операции с арендой
выполнены через MCP `tools/call`. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-mcp-lease-ttl \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Аренда через MCP после перезапуска gateway в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-dfw0dxvn/report.json`, поле
`three_guest_lan_01.compute.mcp_lease_restart`: `phase=complete`. Клиент
получил аренду на 120 секунд через штатный SSH-проброс, установленный
`setup --apply`. Ни аренду, ни MCP-сессию перед перезапуском mock gateway
не закрывали.

PID демона сменился, inode runtime SQLite сохранился. PID compute SSH unit
не изменился. В новой MCP-сессии `lab_renew` вернул `LEASE_EXPIRED` **до
исходного TTL**. `lab_acquire` выдал новый ID для той же группы, после
чего клиент освободил аренду. Все операции с арендой были MCP `tools/call`.
Инженер на workstation получил **11 MCP-инструментов** после перезапуска.
Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-mcp-lease-restart \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Отзыв машинного ключа compute в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-_hh6_wvm/report.json`, поле
`three_guest_lan_01.compute.key_revocation`: `phase=complete`. После удаления
ключа из `authorized_keys` на gateway новый SSH-вход с тем же ключом получил
`Permission denied (publickey)` и код `255`. Через уже открытый туннель CLI
по-прежнему получил 11 MCP-инструментов; PID транспорта не изменился.

Затем fixture закрыл ровно одно соединение `192.0.2.20 → 192.0.2.10:22`.
Автоматический повторный вход штатного unit был отклонён, локальный listener
исчез, и `dutkit connect` вернул `5`. После возврата исходного ключа и
перезапуска того же unit CLI на compute и в инженерской сессии с workstation
снова получил 11 MCP-инструментов. Содержимое unit и PID mock gateway
сохранились. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-compute-key-revocation \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Отзыв инженерского ключа в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-y_sc17qt/report.json`, поле
`three_guest_lan_01.workstation.key_revocation`: `phase=complete`. После
удаления инженерского ключа из `authorized_keys` на compute новый вход с
workstation получил `Permission denied (publickey)` и код `255`. Прежний
клиент tmux оставался подключён к той же панели.

Fixture отдельно закрыл единственное соединение `192.0.2.30 → 192.0.2.20:22`.
Прежний SSH-клиент завершился с кодом `255`, а новый вход по-прежнему
отклонялся. Во время обрыва compute получил **11 MCP-инструментов** через
штатный туннель к gateway с прежним PID.

После возврата исходного ключа новый клиент `tmux 3.5a` присоединился к той же
сессии: PID панели и контрольная метка сохранились. Инженерский SSH-вход с
workstation также подтвердил доступ к **11 MCP-инструментам**. Все три QEMU
остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-engineer-key-revocation \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

### Запрет локального проброса к постороннему порту в LAN-01: PASS

Отчёт `/tmp/opencode/dutkit-vm-p66e8y6r/report.json`, поле
`three_guest_lan_01.gateway.local_forwarding_policy`: `phase=complete`.
Для машинного аккаунта compute эффективная конфигурация gateway показала
`AllowTcpForwarding local` и единственный `PermitOpen 127.0.0.1:18765`.
Клиент с машинным ключом открыл временный listener на `127.0.0.1:38867`
через `ssh -L` к порту `127.0.0.1:22` на gateway. При подключении к listener
gateway отклонил канал `direct-tcpip` с `administratively prohibited`.
Временный listener удалён.

PID штатного SSH unit не изменился. После отказа CLI на compute и в
инженерской сессии с workstation получил **11 MCP-инструментов** через
штатный проброс. Все три QEMU остановлены, контейнер удалён.

```sh
python3 -B tests/vm/harness.py --lan-01 --lan-local-forwarding-policy \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Two-guest LAN-01 compute transport: PASS

Отчёт `/tmp/opencode/dutkit-vm-jj7tfadq/report.json`: `--lan-01`, phase
`complete`. Два гостя Debian 13 x86_64 с разными boot ID и systemd
`257.13-1~deb13u1` загрузились за **40.18 с** (gateway) и **44.64 с** (compute).
У обоих гостевых процессов и контейнера cleanup **PASS**.

- У гостей отдельные overlays. Межгостевой Ethernet передаётся по паре
  взаимных QEMU UDP sockets на loopback внутри Docker `--network=none`.
  Для fixture SSH используются отдельные restricted QEMU management NIC.
- На compute продуктовый `setup --apply --start` с точным подтверждением в
  TTY установил побайтово совпадающий с планом unit. Подтверждён SSH
  `192.0.2.20 → 192.0.2.10:22`; MCP/API слушали только loopback
  (`127.0.0.1:28765` на compute и `127.0.0.1:18765` на gateway).
- CLI `status` вернул `mock`, `connect` подтвердил MCP. Из tools-контейнера
  отдельный engineer-ключ открыл SSH-сессию на compute через ограниченный
  QEMU management forwarding и получил MCP tools и один объект inventory.
- Машинный ключ получил отказ при открытии exec-канала (exit `255`, пустой
  stdout). После ручного `stop` повторный `setup --apply` вернул no-op,
  сохранил unit и манифест и не поднял listener. Gateway остался здоровым
  с прежним PID.

Gateway daemon, машинная и инженерная учётные записи и зависимости подготовлены
fixture. Fixture установил точный сгенерированный `sshd` fragment на gateway;
продуктового gateway apply здесь нет. Это историческая проверка двухгостевого
плеча LAN-01 и engineer SSH из контейнера; workstation не был третьим
LAN-гостем. Для повторения именно этой конфигурации команда ниже относится
к версии harness `7672262`.

| Артефакт | SHA-256 |
|---|---|
| `dutkit` | `871e7397536a4256b081f6cd5ff072332ee31b39cb66069e83f65c3a66b6ee1d` |
| `dutkitd` | `f3e01484ed7f118517531f7ba9d78005a6d02865123db85d334666fb8731f9d2` |
| Compute unit | `6f4ba5cd69a2cb96b8ee536c9809ab0705036c2b446cbe7f46bf8d966c0d0d0d` |
| Gateway fragment | `9e865a471080c2117a1ec539f558f208a6acce4c7f12f6cc1c9161fc8e8894c9` |

```sh
python3 -B tests/vm/harness.py --lan-01 \
  --dutkit target/release/dutkit --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

## Private mock upgrade and binary rollback: PASS

Отчёт `/tmp/opencode/dutkit-vm-cdqcnzjn/report.json`: `--upgrade-fixtures`,
Debian 13 x86_64, phase `complete`, readiness **28.02 с**, cleanup **PASS**.
Две разные пары реальных binaries подписаны временным OpenSSL Ed25519 key;
это тестовые релизы. SHA-256 проверенных новых binaries:
`dutkit` `4309e0d2aa21819d0ec10bed1de26d1cafc9385b298895e6eb7d29b7f131e0cb`,
`dutkitd` `1cfb227beb7faf4bba2cd6fcd76fef3caa8d6511e22e6979b476a2758f57d564`.

- `upgrade --apply` и отдельно подтверждённый rollback переключили оба
  binaries. Health и MCP прошли после явных запусков. Во время обоих
  переключений SQLite сохранила inode, метаданные и хеш. Старый daemon
  после отката прочитал jobs до и после обновления из той же БД и вернул
  исходные job IDs для повторённых idempotency keys.
- Отказ без TTY/точного подтверждения, действующий daemon, старт после
  показа плана, нештатный выход daemon, чужой слот, несовместимая пара,
  неверный pin, подпись, artifact и подписанные неверные arch/schema
  не разрешили переключить пару. После `SIGKILL` launcher живой daemon
  продолжал удерживать блокировку.
- Три реальных `SIGKILL`: при частичной записи пары, до и после переключения
  указателя. Обычный apply и launcher заблокированы; отдельно подтверждённое
  recovery сохранило доказуемо активную пару без повторного переключения.
  Неоднозначный журнал остался нетронутым и блокировал запуск. Непривязанные
  файлы сохранились. Fixture подготовил исходную установку и
  сделал offline backup. Миграция, автоматический restore, production trust
  root и потеря питания не проверялись.

## Product compute uninstall apply and recovery: PASS

Отчёт `/tmp/opencode/dutkit-vm-x7xed5wl/report.json`: `--require-os-uninstall`,
phase `complete`, readiness **24.93 с**, container cleanup **PASS**. SHA-256:
`dutkit` `1b1e6d6bc1a245e7e343133be50a8398fa068f4b085ab21747414c9af9809165`,
`dutkitd` `9451e5d34362dcf53afa6e2779e6afe6924713aee600a8b749903a46d8464359`.

- `setup --apply` создал управляемый unit. `uninstall --apply` с точным TTY
  digest удалил активную и остановленную установку. Unit исчез из systemd,
  forwarded listener исчез; защищённая отметка сохранилась, повтор был no-op.
- Проверены отказ без root, TTY или подтверждения, drop-in и побайтово
  идентичная замена inode после показа плана, чужой unit и зависимость
  `PartOf=`. Оба inode, PID gateway и
  контрольной службы, её файл и контрольные метаданные вне цели сохранились.
- В госте `SIGKILL` остановил **продуктовый CLI** на пяти границах: после intent
  stop, сразу после unlink, после подтверждённого reload, после отметки
  завершения и после intent reload. Обычные setup/uninstall отказались
  продолжать. После отдельного TTY-подтверждения четыре сценария завершились
  вперёд без повторной отправки неопределённой команды. В сценарии с intent
  stop fixture сначала подтвердил блокировку и затем вручную остановил unit;
  в сценарии с intent reload product recovery сохранил `NEEDS_RECOVERY` и
  журнал, который fixture отвёл в частный каталог только для продолжения
  остальных тестов. Это испытание выхода процесса, без имитации потери питания.

## Product compute uninstall plan: PASS

Отчёт `/tmp/opencode/dutkit-vm-tdmle635/report.json`: `--require-os-setup`,
phase `complete`, cleanup **PASS**. `uninstall --plan` распознал собственный
unit в активном и остановленном состояниях, предложил остановку только для
активной службы и отклонил byte-identical чужой unit с `CONFLICT`. Проверены
неизменность unit и manifest, состояния службы и PID, listener и работа MCP
через активный туннель. SHA-256 `dutkit`:
`e354b0ded5d60e0476884815d2bccf882e66db8eb61b553052abbe442e4a1b82`.

## Product compute OS setup: PASS

Отчёт `/tmp/opencode/dutkit-vm-ur494nm4/report.json`: `--require-os-setup`,
phase `complete`, readiness **35.95 с**, cleanup **PASS**. SHA-256 binaries:
`dutkit` `3ca70da314b990a5561f18a4ee53410d28136725ab72e84383344a4ab429b8cf`,
`dutkitd` `2bb6eddd8827ee51f6f58cf404c749d394a6a60f80dd6b6e66abb374208036f4`.
Проверены read-only preview, отказ без TTY и при неверном подтверждении,
отказ занять byte-identical чужой unit, установка без запуска и автозагрузки,
явный запуск с forwarded MCP, неизменность PID при повторе и сохранение
ручной остановки. Gateway PID, sshd-конфиги, accounts, packages, ключи и
проверенная metadata файлов runtime не изменились во время product apply.
Пакеты установил тестовый fixture до проверки. Это один compute-only LAN unit
в same-guest топологии; общий installer и физическое оборудование вне проверки.

## Предыдущий PASS: generated SSH unit, logs и mock lifecycle

2026-12-02, `/tmp/opencode/dutkit-vm-6ctu7r11/report.json`: host/VM/guest `ok=true`,
phase `complete`, container exit `0`, `OOMKilled=false`, cleanup **PASS**.
Readiness — **27.21 секунды**, deadline остался 180 секунд. Гость: Debian 13,
Linux `6.12.118+deb13-cloud-amd64 x86_64`, PID 1 — systemd,
`systemd 257 (257.13-1~deb13u1)`.

- Tools image:
  `sha256:21cb5129d00a5e747545500d542797425b16af041273ec40f64d99ec7fd58c70`.
- Frozen host и реально запущенные guest binaries имеют одинаковые SHA-256:
  `dutkit` — `bea29309fd98c8db0d5837f0f7704f2b257ea88e29c321cb2ef50e9759b13711`;
  `dutkitd` — `7f16cf740db0688528d1b5abe32501bbad1869a41bd9b9cea8b3cc0ce651f69b`.
- Harness SHA-256:
  `035da9f82e4caa1530c7b51d36d4fc34524c24dbd30b426b2634d5b14687fbce`;
  guest script:
  `663d1c975d319010cca58f5fc078629da9abdfefd2eead2f57272478501a2bf3`.
  Все пять source hashes сохранены в report; более поздние изменения этим PASS
  автоматически не покрываются.
- Actual PASS: manual fixture unit, daemon UID 10001, loopback-only listener;
  реальные connect/MCP/status/gateway doctor; inventory/acquire/private binary UART
  logs/release/exchange idempotency; stopped-negative diagnostics без autostart;
  restart invalidation lease/cursor с сохранением completed job key; invalid TOML
  и unsafe credential mode дают failed service без auto-repair; журнал без token/UART.
- `doctor --local`: Debian/SSH/systemd/base packages `pass`, missing tmux `fail`,
  неустановленный generated transport unit `skipped`, operational health false.
  Combined `--gateway --local` при stopped gateway даёт ожидаемый failure без
  stdout, installs, SSH client process, generated unit или autostart.
- Actual generated unit/policy execution: SSH client UID 10001, forwarded
  connect/MCP/status, machine exec denial на стадии channel open (exit 255, без
  stdout), local doctor active `pass` / stopped `warn`, отсутствие autostart и
  восстановление только после явного manual start. Unit/policy bytes не изменялись.
- Actual product `logs --component transport`: root увидел 8 metadata entries только
  выбранного unit; события classified или message_suppressed, без raw MESSAGE.
  Непривилегированный dutkit получил пустой разрешённый OS view без изменения групп;
  history_complete false. Шесть invalid-input cases, ignored gateway globals и
  неизменность sources/stopped services/listeners проверены.
- Фактический inspect подтвердил isolation. QEMU stopped; owned container
  `dutkit-vm-f7bcd3c04de94589851790db26951057` удалён после exact name/label check.
  Host services/firewall/SSH/devices не изменялись. На этом snapshot — 41 offline
  guards PASS и отдельный полный native repository/fmt/Clippy/locked-test gate PASS.

Это **не продуктовый installer и не полная stage-E/MVP приёмка**. Manual gateway
fixture и generated SSH unit устанавливает сам harness только в одноразовом госте.
Distributed generated-unit deployment этим same-guest сценарием не доказывается.

## Как проверяется product compute OS setup

Владелец отдельно разрешил узкий `setup --apply [--start]`: только compute-only LAN,
один generated SSH unit, root + exact TTY-digest, fixed systemd/private state roots.
См. [handoff 0018](../.agents/handoffs/0018-paused-for-opencode-update.md).
Product apply проверяется отдельным запуском `--require-os-setup`.

Подготовлены `setup --plan --local`, no-TTY и declined approval, foreign-identical
unit rejection, install без start/enable, explicit start с forwarded MCP, repeated
apply no-op и сохранение manual stop. Новый selected compute имеет только роль
compute; logical workstation отдельный, его неиспользуемые SSH paths не пробуются.
Offline CLI plan такой topology уже даёт прежние generated unit bytes.

PTY driver даёт настоящие stdin/stderr TTY, читает digest только из displayed JSON
plan после exact approval prompt, не из предыдущего preview и не через argv.
Timeout 20 секунд, stdout/stderr по 64 KiB; на ошибке child process group завершается,
mutation не повторяется. Текущий исходник executor подтверждает этот prompt,
exit 2/no-TTY, 7/decline, 4/conflict и nested `data.os_setup`. Review metadata проверяется отдельно: only
install_unit/daemon_reload/start, без enable/stop/restart/packages или health claim.

Продукту не приписывается установка prerequisite packages. Tools image скачивает
tmux с полной dependency closure через empty dpkg status, только на container
build-time. Package-only preflight:
`/tmp/opencode/dutkit-vm-packages-2ybw9xf4/packages.json`,
image `sha256:d8821760a9166051150b535ea3e31e07fda43ec585c0bac984dc9093bdd868ab`.
Это подготовка 10 публичных Debian packages (5415444 bytes), **не VM/product PASS**;
owned metadata containers удалены. Strict package allowlist также проверен внутри
того же isolated image. Разрешены только reviewed package prefixes, regular single-link
amd64 debs, по 16 MiB/64 MiB total; остальные файлы не передаются.

Guarded run передаёт packages в root-private каталог с hash index; fixture
устанавливает только отсутствующие dependencies без сети, до product setup. Уже установленные
base packages не обновляются ради теста. Проверки продукта отдельно требуют
неизменности packages/accounts/sshd/key metadata/runtime file metadata; SQLite и
private key contents для этих проверок не открываются. Бинарник без новых flags
остаётся в явно отмеченном manual mode. Новый test-only `--require-os-setup` запрещает
выдать такой fallback за product acceptance. **53 offline guards PASS**;
полный native gate: **498 выполнений Rust-тестов** и Clippy/fmt PASS,
`/tmp/opencode/dutkit-os-setup-native-gate.log`.

## Дополнительный срез: generated systemd SSH transport

Выполнен отдельный guest-only сценарий: настоящий `dutkit setup --plan --host`
генерирует compute unit и gateway sshd Match policy. Harness вручную устанавливает
полученные bytes без изменения ExecStart и без drop-in overrides, проверяет
`sshd -t`, reload гостевого sshd и стартует unit через гостевой systemd.

Это явно **same-guest self-SSH**: logical gateway и compute — разные topology IDs,
но оба адреса `127.0.0.1`; compute также несёт роль workstation. LAN route ведёт
`127.0.0.1:28765` к mock gateway `127.0.0.1:18765`. Distinct-host/NAT deployment
этим сценарием не доказывается; отдельная распределённая матрица описана в
[transport acceptance](topology-acceptance.md).

Fixture SSH key создаётся внутри гостя, known_hosts задан из его существующего
host public key. SSH client работает от UID 10001; forwarding account — UID 10002,
unusable password hash, nologin shell, publickey-only generated policy, MaxSessions 0.
Root harness доступ сохраняется: AllowUsers расширяется только на fixture account.
Generated policy и unit сверяются byte-for-byte; raw keys/journal не экспортируются.

Сценарий требует forwarded actual CLI connect/MCP/status, запрет exec для machine
account, loopback-only listener, local doctor `pass` для active unit и `warn` для
stopped unit без autostart. После stop forwarded connect обязан не работать, прямой
gateway health — работать; только явный manual start должен восстановить forwarding.
Операции с побочными эффектами не повторяются автоматически.

Generated unit SHA-256:
`75a2283a73d7c38ec69bfbf62849c460b8182936007b2976541ad4a236175970`;
sshd policy:
`9e865a471080c2117a1ec539f558f208a6acce4c7f12f6cc1c9161fc8e8894c9`.
Эти hashes совпали с actual CLI plan-only проверкой до VM и с guest-installed bytes.

Краткая диагностика до PASS: `dutkit-vm-f15h85sb`, `dutkit-vm-i4yelt05` и
`dutkit-vm-blm1y0go` показали readiness failure. Последний установил: unit active,
listener существует, HTTP `FORBIDDEN`. Причина — expected forwarded Host authority
не была разрешена ручным gateway fixture. Добавлен существующий exact
`--allow-host 127.0.0.1:28765`, не wildcard и не изменение generated SSH unit/policy.
`dutkit-vm-dzeilqxs` подтвердил forwarded CLI/MCP, но обнаружил слишком узкую проверку
SSH denial wording; она исправлена на channel-open rejection с отдельным guard,
который не принимает authentication failure за policy denial. Все failed-run
containers/QEMU очищены; их snapshots не объявлялись PASS.

Предыдущий manual-only baseline `/tmp/opencode/dutkit-vm-timym54t/report.json`
остаётся отдельным actual PASS на `d6322508…` / `001b89d5…`: boot 29.71 секунды,
29 offline guards и cleanup PASS. Generated-unit execution ему не приписывается.

## Запуск и ограничения

Требуются Python 3.11+, Docker и уже доступный локально pinned Debian base.
Сначала собрать binaries отдельно; harness только копирует их и фиксирует hashes:

```sh
python3 -B -m unittest discover -s tests/vm -p 'test_*.py'
python3 -B tests/vm/harness.py \
  --dutkit target/release/dutkit \
  --dutkitd target/release/dutkitd \
  --base-image debian:13-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
```

Для будущей приёмки fresh OS-setup binary к команде добавляют
`--require-os-setup`. Старый release с этим требованием не считается PASS.

Offline guards не запускают Docker/downloads/VM. Сборка tools image ограничена
900 секундами, выполнение контейнера — 900, SSH/cloud-init readiness — 180,
guest product script — 240. Повторяются только bounded read-only readiness/status
probes; VM и guest mutations автоматически не перезапускаются.

## Образ и доверие

Официальный источник — [Debian cloud build 20261130-2678](https://cloud.debian.org/images/cloud/trixie/20261130-2678/),
`debian-13-genericcloud-amd64-20261130-2678.qcow2` (343998464 bytes).
[Официальный SHA512SUMS](https://cloud.debian.org/images/cloud/trixie/20261130-2678/SHA512SUMS):

`f5bb8e84eb2b99de53f38b2cfaad68364bdcebace3007235c367678f03b628d18b09fc20ee214c25c85a6f3e6eb4cdb68fce9978337e8939ca1f35d76ecf8407`

URL не входной параметр. Download ограничен 512 MiB/600 секундами и socket timeout
30 секунд. Разрешены только exact официальный URL и обнаруженный Debian HTTPS
redirect на тот же dated файл зеркала `gemmei.ftp.acc.umu.se`. Образ сверяется с
pinned SHA-512 и опубликованным checksum document; документ сохранён в tools image.
Это TLS/checksum evidence, **не независимая signature verification или решение
о доверии релизам DutKit**. APT repositories не snapshot-pinned; image ID и версии
пакетов входят в report. Проверенный tools stack: QEMU/qemu-utils
`1:10.0.13+ds-0+deb13u1`, OpenSSH `1:10.0p1-7+deb13u4`, Python `3.13.5-1`,
genisoimage `9:1.1.11-4`, Docker server `29.9.3`.

## Изоляция, диагностика и артефакты

- Контейнер `dutkit-vm-<UUID>` с exact ownership labels: UID/GID 10001,
  network none, cap-drop ALL, no-new-privileges, private IPC/cgroup namespace,
  3 GiB RAM без дополнительного swap, 2 CPU, 256 PID. Нет privileged, KVM/devices,
  bind mounts, Docker socket, host networking, published ports. Перед запуском
  фактический inspect проверяет эти ограничения, не только command flags.
- QEMU TCG `-cpu max`, 768 MiB, 2 vCPU, nodefaults, display none, явная эмулируемая
  VGA (не host GPU), builtin virtio RNG. Slirp restrict=on; SSH hostfwd
  `127.0.0.1:2222` существует только внутри контейнера, не на host. Guest не имеет
  внешней сети; package/image downloads происходят только на container build-time.
- Base qcow2 mode 0400; runtime через private overlay. Synthetic cloud-init seed,
  keys и credentials создаются при umask 077. SSH host key pinned заранее;
  StrictHostKeyChecking=yes, без accept-new и ambient SSH config/agent/host secrets.
- Firmware debugcon port 0x402 и serial пишут private файлы внутри контейнера.
  Failure report содержит только fixed marker booleans. Boot-only Unix monitor
  имеет только два фиксированных read-only запроса: info status и info registers;
  ответы ограничены 32 KiB/2 секундами каждый. Экспортируются status/IP/CS, не
  general registers, память или raw text. Transport failure journal экспортируется
  исключительно как фиксированные error-category names.
- Context — пять allowlisted source files, payload — два frozen binary.
  На host экспортируется только allowlisted report, не disks/seed/keys/tokens.
  Private `/tmp/opencode/dutkit-vm-*` (0700; portable temporary fallback) сохраняет
  reports, frozen binaries, source/payload tar и build log вне Git. Cleanup удаляет
  только exact owned container после label/name check; tools cache может сохраняться.

Не проверяются: продуктовый OS/package/service executor, release trust и upgrade/
migrations, реальные USB/udev events/adapters, power/flash/reset, ARM VM и полный
MVP. Даже successful generated-unit test не будет продуктовым installer acceptance.

## Краткая история boot failures

`dutkit-vm-iqpsuwhb` и `dutkit-vm-j2ubi419`: 180-second boot failure, serial 56 bytes,
Linux milestones отсутствовали; OOM не было. `dutkit-vm-te0q35_s` добавил правильный
SeaBIOS debug port и private monitor: BIOS выбрал hard disk, CPU running, CS=a000,
IP=0000fe11. Mode/segment base не экспортировались, линейный адрес не доказан.

Один целевой configuration change — `-device VGA` при прежнем display none — дал
boot 30.66 секунды в `dutkit-vm-hu52bg25`; остальные boot/isolation/deadline параметры
не менялись. Это подтверждает missing emulated VGA как fixture cause, не конкретный
внутренний дефект GRUB. Следующий harness RED: отсутствующий в PATH `systemd`
launcher; исправлен на `systemctl --version`. После этого получен baseline PASS
выше. Все названные QEMU/containers остановлены/удалены по ownership checks.

Другие ранние исправления: exact official mirror redirect, bounded download budget,
passwd entry UID 10001 для OpenSSH tools, read-only SSH probe timeout в пределах
общего boot budget. Отдельный поздний `/tmp` ENOSPC устранён владельцем сохранением
старых архивов вне tmpfs; он не считался причиной раннего boot failure.
