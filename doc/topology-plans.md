# Топология и чистые планы этапа E

## Реализованный ограниченный срез

`dutkit_core::topology::Topology::parse(&str)` разбирает только TOML размером
до 1 MiB включительно. `ReviewablePlan::for_host(&topology, "compute")` выбирает
один явно именованный хост. Оба API чистые: не читают упомянутые файлы, не
открывают сеть/оборудование/SQLite, не запускают процессы и не меняют ОС.
Core API дополнен helpers в `crates/dutkit/src/lifecycle_cli.rs`; подключение
helpers к верхнеуровневому CLI выполняется отдельной интеграцией. Применение
инфраструктурных планов не реализовано.

Первый целевой дистрибутив — Debian 13; один файл `topology.toml` согласован
владельцем. **Точные поля ниже — предлагаемое техническое представление**, не
утверждённый новый публичный контракт. См.
[ADR 0009](adr/0009-debian13-topology.md).

## Предлагаемая схема v1

[Полный NAT-пример](../config/topology.example.toml) использует:

- `schema_version = 1`.
- `[[hosts]]`: `id`, непустой `roles = ["gateway", "compute", "workstation",
  "bastion"]` с нужным подмножеством без повторов; `ssh_address`, `ssh_port`,
  явные локальные `user`, `uid`. Все четыре роли можно совмещать любым образом.
  Роли доступа observer/tester/operator сюда не входят. UID/user — декларация,
  соответствие реальной ОС не проверяется. Root/роль не подставляются автоматически.
- `[[ssh_access]]`: `id`, `initiator`, `target` — host IDs; `user` — аккаунт на
  target; `key_file`, `known_hosts_file` — абсолютные **локальные для initiator**
  ссылки. Файлы не копируются и не читаются. Нет raw credentials, shell,
  произвольных SSH options, exec или URL для скачивания.
- `[[routes]]`: уникальный `id`, `mode = "lan" | "nat"`, `gateway`, `compute`,
  `workstation` — host IDs с соответствующими ролями; `mcp_port`, `agent_port`.
  Для NAT обязательны `bastion`, `bastion_mcp_port`, `bastion_ssh_port`.
  Для LAN эти NAT-поля запрещены.
- Ссылки `machine_access`, `gateway_access`, `engineer_access`, `jump_access`
  указывают на SSH-доступы. Доступ обязателен, когда требуется соответствующий
  SSH-переход; при совмещении неиспользуемый доступ можно опустить. Если ссылка
  всё же дана, её initiator/target должны соответствовать маршруту.

`Id` допускает только ASCII буквы/цифры/`_`/`-`, длина 1–128. DNS/IP серверов
проверяются синтаксически, без DNS: нет wildcard, unspecified/multicast IP,
пробелов, options, пустых DNS labels. IPv4/IPv6 допустимы. Локальные пути
ограничены ASCII буквами/цифрами/`/._-`; запрещены `~`, shell expansion,
`.`/`..`, пустые компоненты и относительные пути. Это ссылки, не доказательство
безопасных permissions или наличия ключа.

Все структуры отклоняют неизвестные поля. Порты — 1–65535. Повторные host,
route/access IDs, отсутствие нужной роли/хоста/SSH-доступа и несовместимые
initiator/target отклоняются. Ошибка всегда статическая:
`invalid topology: check schema, hosts, routes and limits`; parser body,
входные адреса, пути и возможные секреты в ошибку не попадают.

`lab.toml` остаётся отдельной конфигурацией устройств/runtime; topology TOML
не меняет его schema. Credentials MCP/API настраиваются отдельно от SSH.

## Направления и совмещение

| Режим | Инициатор → SSH server | Назначение |
|---|---|---|
| LAN | compute → gateway | `-L 127.0.0.1:agent_port:127.0.0.1:mcp_port` |
| LAN | workstation → compute | Интерактивный доступ инженера |
| NAT | gateway → bastion | `-R 127.0.0.1:bastion_mcp_port:127.0.0.1:mcp_port` |
| NAT | compute → bastion | Local MCP от bastion и reverse SSH compute |
| NAT | workstation → bastion → compute | `-W` jump к loopback reverse SSH |

`machine_access`: compute → gateway в LAN, compute → bastion в NAT.
`gateway_access`: gateway → bastion. `engineer_access`: workstation → compute.
`jump_access`: workstation → bastion. Интерактивный аккаунт compute не может
совпадать с forwarding-only аккаунтом на том же target; key reference инженера
не может совпадать с машинной на том же initiator. Реальное содержимое ключей
здесь не проверяется.

Совмещённые роли не создают self-tunnels. Gateway+compute использует напрямую
`mcp_port`. Gateway+bastion не создаёт reverse MCP: compute направляет local
forward на `mcp_port` bastion. Compute+bastion использует локальный reverse MCP
и свой прямой SSH; workstation+bastion обращается к локальному reverse SSH без
jump. Workstation+compute не требует engineer SSH. Все роли на одном хосте
дают один gateway runtime и локальный MCP endpoint без SSH.

Конфликты вычисляются по **реальному host ID listener**, включая совмещённые
роли, SSH service port каждого хоста, gateway MCP и реально создаваемые local/
reverse forwards всех routes. Численно одинаковые порты на разных хостах
разрешены. Sharing одного listener несколькими routes пока не поддержан:
повторная декларация считается конфликтом даже для одного назначения.
Host IDs — явная идентичность машин; DNS aliases или фактическое размещение
проверяются отдельно, parser не угадывает их по адресам.

## Результат плана и forwarding-only рекомендации

`ReviewablePlan` содержит `host`, `roles`, `target_os = "debian13"`, `steps`,
`routes`, `files`, `required_packages`, `package_checks`, `restrictions`.
Публичные типы плана сериализуются через serde; `Step` имеет discriminator
`kind`, роли, режимы и направления сериализуются в snake_case.
`Step` — один `GatewayRuntime` для gateway, `AgentEndpoint` для compute или
`Ssh`. `ssh_steps()` возвращает только соединения, инициируемые выбранным хостом;
`restrictions` относятся только к SSH server на выбранном хосте. Remote
администраторы должны самостоятельно выбрать свои host plans.

`SshStep.arguments` — `Vec<String>` без executable/склейки в shell; forwarding
также представлен типизированными `Forward` с направлением и портами.
`Jump` — отдельный массив SSH `-W` arguments с отдельными credentials. Для него
нужна будущая типизированная stdio wiring: итоговый argv не является готовым
самостоятельным ProxyCommand. Нельзя превращать его в неэкранированную строку.
План требует отдельной проверки host keys bastion и конечного compute через
явные known-host references и `HostKeyAlias` конечного сервера. `-F /dev/null`,
`StrictHostKeyChecking=yes`, `IdentitiesOnly=yes`, `IdentityAgent=none`,
`BatchMode=yes`, отказ agent/X11 forwarding включены в аргументы.

Все MCP и forwarding listeners фиксированы на `127.0.0.1`; нет поля для
публичного MCP bind. `ForwardingRestriction` задаёт точные `permit_open` и
`permit_listen`, `GatewayPorts no`, `MaxSessions 0`, запрет PTY, agent/X11,
TUN/TAP и shell/exec/subsystems (включая SFTP). `allow_tcp_forwarding()`
рекомендует `local`, `remote`, `yes` или `no` по разрешённым направлениям;
пустой permit list означает sshd `none`, **не отсутствие ограничения**.
`authorized_key_options()` и одноимённое metadata-поле возвращают `restrict`, `port-forwarding` и точные
`permitopen`/`permitlisten` options без ключевого материала. Они действуют только
вместе с аккаунтными ограничениями sshd, не являются полноценной конфигурацией.
У bastion reverse endpoint на стороне инициатора остаётся ответственностью
доверенного клиента: `PermitListen` не проверяет его конечный локальный target.

## Review-only шаблоны управляемых файлов

`files` теперь содержит **только содержимое предлагаемых файлов**, без записи
на диск. Относительные пути — `systemd/dutkit-<route>-<access>.service` и
`sshd/dutkit-<route>-<access>.conf`, не `/etc/...`. Первоначальное описание
пустого `files` в технической части ADR 0009 относится к предыдущему срезу.
Runtime gateway unit, интерактивный SSH инженера и jump не превращаются в
службы: транспортный unit генерируется только для неинтерактивного SSH без jump.

`ExecStart=/usr/bin/ssh` содержит отдельно quoted systemd arguments, без shell
или joined ProxyCommand. Кавычки и backslash экранируются, `%` превращается в
`%%`, `$` — в `$$`; управляющие символы запрещены. Явный `User=` берётся из
выбранного host, root не подставляется. `Restart=on-failure` касается только
транспортного соединения, не повторяет аппаратные операции. `NoNewPrivileges`,
`PrivateTmp`, `ProtectSystem=strict`, `ProtectHome=read-only` — предлагаемые
sandbox directives, **не проверенное поведение systemd на целевой ОС**.

SSH drop-in содержит `Match User` для указанного машинного аккаунта, точные
`PermitOpen`/`PermitListen` или `none`, разрешённое направление TCP forwarding,
`GatewayPorts no`, `MaxSessions 0`, `ForceCommand /usr/bin/false`, отказ PTY,
agent/X11/TUN и Unix-domain forwarding. `Match all` завершает каждый шаблон.
Авторизация только publickey; ключи и `authorized_keys` не генерируются.
Перед возможной установкой администратор должен проверить account/Include
ordering и совместимость с существующим sshd policy. Несколько ограничений
одного username на одном host пока отклоняются при построении плана: нельзя
полагаться на порядок Match sections или незаметно объединять права ключей.

План ограничен 64 файлами, 64 KiB на содержимое одного файла и суммарно 1 MiB;
коллизии относительных имён отклоняются. Неиспользуемые пути к private keys
не читаются. Пакеты — декларативные Debian dependencies: OpenSSH client/server,
`tmux` на compute и `systemd` при наличии транспортных units. Каждая запись
`package_checks` имеет `status = "not_checked"`: package manager не запускается.
Нет sudo, изменения host access, key rotation, служб, SSH, пакетов или hardware.

## Локальные CLI helpers

`lifecycle_cli` экспортирует clap `Args` и async handlers:

- `SetupArgs { topology: PathBuf, host: String, plan: bool }`,
  `setup(&SetupArgs, output_json: bool) -> u8`: обязательные `--topology`,
  `--host`, **`--plan`**. Без `--plan` отказ, не переход к установке.
- `InitArgs { topology: PathBuf }`, `init(&InitArgs, bool) -> u8`: только
  `--topology`. Создаётся новый локальный draft из example TOML с mode 0600;
  overwrite, symlinks и небезопасные parents запрещены. Placeholder hosts/users
  в draft не означают одобрение конкретного deployment.
- `DoctorArgs { topology: PathBuf, host: String }`,
  `doctor(&DoctorArgs, bool) -> u8`: read-only plan validation. Только
  `topology_plan` имеет `pass`; проверки ОС/пакетов/служб/SSH/API/hardware —
  `skipped`, `operational_health_verified = false`. Нет сетевых проб или exec.

`load_plan(&Path, &str)` и `create_draft(&Path)` доступны embedding callers;
`doctor_checks()` даёт ограниченную матрицу read-only checks. Успех возвращает
0, неверный/небезопасный ввод — 2, ошибка вывода — 1. JSON содержит `ok` и
`data`/`error`; text mode печатает читаемый JSON либо статическую диагностику
в stderr. Ошибки не возвращают входные пути, addresses, TOML body или secrets.

Чтение topology использует защищённый core reader: Linux, regular file текущего
UID, mode 0600, один hardlink, не более 1 MiB, без symlinks и недоверенных
ancestors. Проверяются размер/identity и metadata до/после bounded read.
Поэтому исходный example с mode 0644 нужно сначала скопировать в частный файл
или создать draft. Это не чтение SSH keys/known_hosts.

Создание draft на Linux проходит через отдельный core helper
`topology::create_local_topology_draft`, использующий rustix `openat` и закреплённые
directory descriptors. Он отвергает symlink components и `.`/`..`, проверяет owner/mode
ancestors и parent, использует exclusive `create_new`, mode 0600, fsync файла
и directory. Final parent должен принадлежать текущему UID и не быть writable
группой/остальными. Других файлов/каталогов helper не создаёт; при ошибке записи
может остаться только новый неполный draft, который не удаляется автоматически.
Init на других ОС возвращает отказ. Root или услуги удалённых машин не нужны.

## Проверки и границы доказательства

Pure integration tests `crates/dutkit-core/tests/topology.rs` проверяют LAN,
NAT, все 256 размещений четырёх ролей по четырём именам (включая все классы
совмещения), route arguments, loopback-only listeners/restrictions, строгую
схему, размеры, конфликты портов и статические ошибки без входного текста.
Добавлены unit tests systemd escaping и host-scoped snapshots/assertions
transport/sshd templates. `crates/dutkit/tests/lifecycle_plans.rs` компилирует
helpers отдельно от main до интеграции и проверяет обязательный `--plan`,
exclusive 0600 draft, отказ symlinks/unsafe parents/oversize input, сериализацию
плана и doctor без ложного service health.

Нужны отдельные реальные Docker Debian 13/OpenSSH tests: разрешённые каналы и
отказы shell/exec/SFTP/PTY/agent/X11/TUN/посторонних forwards; отказ MCP без его
credentials; NAT ingress restrictions и матрица §2.4; host-key mismatch,
обрывы и восстановление обоих каналов, session persistence и сохранение policy.
Даже если отдельная статическая Docker fixture проходит SSH-проверки, это не
доказывает приёмку **этих сгенерированных файлов**, пока harness не использует их.
До такой проверки профили — рекомендации, не проверенное усиление OpenSSH.
Docker не заменяет VM/systemd lifecycle acceptance и не доказывает hardware.
Stage E целиком, применение плана и E2 release trust/upgrade/uninstall здесь
не реализованы и не объявляются завершёнными.
