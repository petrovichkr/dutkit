# Debian 13: изолированная VM-приёмка mock gateway

## Последний подтверждённый PASS: generated SSH unit и mock lifecycle

2026-12-02, `/tmp/opencode/dutkit-vm-pwur3yxu/report.json`: host/VM/guest `ok=true`,
phase `complete`, container exit `0`, `OOMKilled=false`, cleanup **PASS**.
Readiness — **25.84 секунды**, deadline остался 180 секунд. Гость: Debian 13,
Linux `6.12.118+deb13-cloud-amd64 x86_64`, PID 1 — systemd,
`systemd 257 (257.13-1~deb13u1)`.

- Tools image:
  `sha256:5032b4d79714aedbac7f02dfb9e5fc853e179e116d6ec6c2ad946e99d54fbe59`.
- Frozen host и реально запущенные guest binaries имеют одинаковые SHA-256:
  `dutkit` — `1d433fa60a64fbebb8e02a92c449f50891768dde5f2e486674b2033d73bcaa12`;
  `dutkitd` — `9b1e299ec39b9771b767ee75c7ff6b03898bc10c0375f90a40fe05ed3fe851f4`.
- Harness SHA-256:
  `035da9f82e4caa1530c7b51d36d4fc34524c24dbd30b426b2634d5b14687fbce`;
  guest script:
  `2197b3ebd4bc909f88bd4d4db3a4968ee31206b97a7afc59556bfc253cea9b47`.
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
- Фактический inspect подтвердил isolation. QEMU stopped; owned container
  `dutkit-vm-ad4a255130da4d64a3b9ba86496ed5c6` удалён после exact name/label check.
  Host services/firewall/SSH/devices не изменялись. На этом snapshot — 36 offline
  guards PASS и отдельный полный native repository/fmt/Clippy/locked-test gate PASS.

Это **не продуктовый installer и не полная stage-E/MVP приёмка**. Manual gateway
fixture и generated SSH unit устанавливает сам harness только в одноразовом госте.
Distributed generated-unit deployment этим same-guest сценарием не доказывается.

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
