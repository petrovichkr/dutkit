# Ограниченный локальный OS setup

Первый исполняемый профиль — **только compute-only LAN**, один маршрут и ровно
один сгенерированный неинтерактивный SSH unit без jump. Это не общий installer,
не поддержка NAT/co-location/gateway/workstation/bastion и не завершение E/E2.
Проверка настоящего apply разрешена только в отдельно согласованной одноразовой
Debian 13 VM, не на машине разработчика.

```text
dutkit setup --topology <protected.toml> --host <compute> --plan
dutkit setup --topology <protected.toml> --host <compute> --plan --local [--start]
dutkit setup --topology <protected.toml> --host <compute> --apply [--start]
```

`--plan` без `--local` сохраняет прежний offline JSON: не проверяет ОС, аккаунты,
пакеты, ключи или systemd. `--start` с таким offline plan запрещён.
`--plan --local` требует локальный real/effective UID 0 и добавляет `data.os_setup`
к прежним files/routes/steps. Проверка допустимости топологии выполняется до
OS probes. Apply подразумевает local; одновременно plan/apply запрещены.

## Условия до применения

- Debian 13, systemd 257. Уже установлены **все четыре** пакета из generated plan:
  `openssh-client`, `openssh-server`, `tmux`, `systemd`. Ни один не устанавливается
  продуктом и отсутствие tmux не игнорируется.
- Выбранные `Host.user`/`Host.uid` совпадают с единственной локальной записью
  `/etc/passwd`; root/UID 0 и неоднозначные UID запрещены. Файл bounded, root-owned,
  regular, single-link, без group/world write. NSS verification не вызывает
  `getent`, NSS, SSH или сеть.
- Поддерживаемый NSS профиль намеренно узкий: единственная строка `passwd: files`
  либо `passwd: files systemd`. Custom action clauses, compat, LDAP/SSS, неизвестные
  политики и иной порядок отклоняются. Это проверка существующего аккаунта,
  не изменение NSS/account configuration. После start наблюдается runtime UID
  службы из manager `UID`, не только текст `User=` в unit.
- Private key уже существует: declared UID, regular single-link 0600. Known-hosts:
  declared UID 0600/0644 либо root 0644. Файлы доступны declared UID; предки
  принадлежат root/declared UID, доступны для traversal и не writable посторонним,
  кроме root-owned sticky directories. Metadata читается через NOFOLLOW/O_PATH:
  payload ключей/host identities не читается, не копируется и не выводится.
- OS directories открываются по NOFOLLOW FD-цепочке, root-owned, без group/world
  write. ASCII basename имеет префикс `dutkit-` и суффикс `.service`, не более
  240 байт. Маски, aliases, foreign identical files, shadow fragments и relevant
  exact/prefix/global drop-in directories отклоняются, даже если drop-in пуст.
  Проверяются fixed `/etc`, `/run`, `/usr/local/lib`, `/usr/lib` systemd roots,
  transient/control/attached/generator roots и состояние manager.
  Bounded metadata scan этих roots (не более 32768 entries) также запрещает
  aliases и dangling `.wants`/`.requires`/`.upholds` links выбранного unit:
  публикация не должна случайно активировать чужой boot intent. Чужие unit
  payloads не читаются; link targets не исполняются и не разыменовываются.
  Читаемые regular metadata/config files сначала проверяются через O_PATH;
  I/O handle открывается только для удерживаемого проверенного inode через
  procfs с повторной проверкой identity. FIFO/socket/device names не открываются
  для I/O. После daemon-reload generator directories могут законно получить
  новые inode: их содержимое повторно проверяется на shadows/drop-ins/links,
  а постоянные write/state anchors остаются pinned.

Отсутствующие prerequisites дают статическую ошибку без credential contents,
package output или service output. Проверка не выполняет key-health/SSH handshake
и не получает host keys. Неизвестный host будет отклонён generated strict
host-key policy, только если оператор явно запросил start.

## Подтверждение и фиксированные изменения

Apply требует **обоих** stdin/stderr TTY. После локального review оператор вводит
ровно показанный 64-символьный digest с newline. EOF, другой digest, suffix/CRLF
или изменившийся snapshot ничего не применяют. Нет `--yes`, digest argument,
caller-selected OS root, sudo, произвольных commands/executable paths или
production environment/test overrides.

Единственные файлы установки:

- `/etc/systemd/system/<exact-generated-basename>`: root, 0644, byte-for-byte
  generated unit. Не переписываются даже комментарии `Review only` исходного
  шаблона.
- `/var/lib/dutkit-os-setup`: создаваемый только после approval root 0700 state
  directory; manifest/pending schema 1, root 0600, bounded internal metadata.
  Existing unowned state directories не принимаются автоматически.

Никаких package/account/sshd/binary/runtime-DB изменений, boot enable symlinks,
остановки или перезапуска других служб. Допустимые эффекты:
`/usr/bin/systemctl --no-pager --no-ask-password daemon-reload` и, только при
явном `--start`, `… start -- <exact-unit>`. Reads — fixed `systemctl --version`,
bounded `show` properties и `dpkg-query` для четырёх типизированных пакетов.
Environment очищается; stdout/stderr каждого процесса ограничены 64 KiB,
read deadline 2 секунды, effect deadline 5 секунд. Автоповторов эффектов нет.

Перед start повторно проверяются prerequisites, filesystem identity, exact
`FragmentPath`, пустой `DropInPaths`, disabled `UnitFileState` и inactive/dead
состояние. Active/running принимается только с declared runtime UID.
После start фиксируется одно bounded наблюдение, не бесконечный health wait.
Output не утверждает SSH forwarding, API/MCP или physical hardware health.

## Идемпотентность и неопределённые исходы

Неизменный повтор — без file writes, daemon-reload или start, в том числе если
оператор вручную остановил службу. Новый явный `--start` для inactive owned unit
требует нового exact-plan TTY approval. Already active unit — no-op.
Ручные edits/mode/inode/hash drift, изменившийся generated content, повреждённый
manifest и чужие файлы блокируют применение; upgrade/adoption не выполняются.

Nonblocking kernel flock удерживает private state directory на весь apply.
При штатном завершении lock снимается явно, даже если временная копия FD
ещё остаётся у процесса между `fork` и `exec`.
До unit publication записывается и fsync-ится pending intent; до каждого service
dispatch добавляется fsync-нутый schema-1 intent record. `pending.json` —
внутренний журнал JSON records, не публичный импортируемый план.
Unit публикуется через exclusive temporary file, fsync, NOREPLACE rename и parent
fsync. Manifest фиксируется только после проверок; затем pending удаляется и
state directory fsync-ится. Перед append/delete pending сверяется named inode
с удерживаемым FD; подмена имени не удаляется «по догадке».

Timeout, прерывание, nonzero effect или ошибка после intent оставляют
`NEEDS_RECOVERY` и блокируют обычный повтор. Убийство systemctl **не доказывает**
остановку manager job или SSH unit; generated systemd restart policy может
продолжать действовать. Нет автоматического повторного start/reload, удаления
чужого состояния или попытки «починить» journal. Нужен ручной административный
разбор journal, unit/manifest metadata и фактического состояния systemd. Product
recovery незавершённого `setup` остаётся ручным; отдельный recovery ниже
относится к журналу удаления.

## Проверки и граница доказательств

Native tests используют только private filesystem fixtures и typed fake driver:
install/no-op/manual stop/explicit start, prerequisite drift, foreign/mask/
drop-in/link/mode/manifest conflicts, approvals, lock и abrupt child-process
exit перед fake dispatch. Это не power-loss proof. CLI process tests проверяют
offline shape, invalid modes, non-TTY/root rejection и bounded owned subprocess
fixtures; они не вызывают host systemctl/dpkg/journal. Настоящие root/TTY/service
эффекты и forwarding acceptance требуют отдельного VM протокола.
## Удаление и завершение после прерывания

Допустим тот же compute-only LAN профиль, которому принадлежит установленный
unit ([ADR 0012](adr/0012-compute-lan-os-uninstall.md)). Нужен локальный root;
применение требует точного digest в обоих TTY, как для `setup`.

```text
dutkit uninstall --topology <protected.toml> --host <compute> --plan
dutkit uninstall --topology <protected.toml> --host <compute> --apply
dutkit uninstall --topology <protected.toml> --host <compute> --recover --plan
dutkit uninstall --topology <protected.toml> --host <compute> --recover --apply
```

`--plan` не меняет файлы и службы. У отсутствующей установки `owned: false` и
пустой `actions`; чужой или изменённый unit отклоняется. У собственного unit
план описывает остановку при необходимости, удаление файла, reload и перенос
манифеста в `retired.json`. При несовпадении снимка после подтверждения apply
отклоняется. Ключи и пакеты SSH для удаления не требуются.

Журнал удаления блокирует обычные команды изменения. `--recover --plan`
показывает `journal_checkpoint`, текущее наблюдение и оставшиеся действия;
`recovery_blocked: true` означает, что продолжение требует ручного разбора.
Повторная отправка неопределённых `stop`/`daemon-reload` запрещена. Если после
неопределённого stop наблюдается отсутствие процессов и задания у уже
остановленного unit, recovery может продолжить без нового stop. Reload без
зафиксированного подтверждения не возобновляется автоматически даже при
`not-found`. Recovery не восстанавливает и не запускает туннель.
