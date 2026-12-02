# Изолированная Docker-проверка mock workspace

## Compute-only OS setup

`python3 tests/docker/verify.py` прошёл форматирование, Clippy и **498 выполнений
Rust-тестов** со срезом product OS setup и обновлённым lockfile. Снимок исходников
`ae4f79b7b185059aebc1758a204043a2023303bf17486ffe707ce45189b00c16`,
образ linux/amd64
`sha256:59b733203d8e6922911d239d2a651ed19fea7be44d95af70cadbb179a29fcbd4`.
Само применение проверялось отдельно в [одноразовой Debian 13 VM](vm-acceptance.md).

## Контрольная точка `4757391`

Чистый checkout `4757391` прошёл `python3 tests/docker/verify.py`:
форматирование, Clippy и **460 выполнений Rust-тестов**. Снимок исходников
`9c4dda011e507a6055177c91e25534917bc042f3a6de0e782d7c52af6e07a7ba`,
образ linux/amd64
`sha256:0b0729710cdd9bb06b0bb3813cdb9382fd28e2a86546060e56850812ccb4d060`.
В срезе есть offline release review и transport journal CLI; product
`setup --apply` в этой контрольной точке ещё не реализован.

## Актуальный software source gate, 2026-12-02

`python3 tests/docker/verify.py`: **PASS**, fmt, workspace all-target Clippy
`-D warnings`, **420 Rust test executions**. Некоторые helper tests исполняются
в нескольких targets; unique-test count и coverage percentage не заявляются.
Snapshot `4b1fe2dcae62a15f9deb395185ed752dfa8f4f208f672c6cb8f7695474df180e`;
image `sha256:c8d71aaa4667108c4151803c17e9f2443a521137d8eaec0a471e9677176b5958`,
tag `dutkit-mock-verify:5b974dfe6d874b2c9b7c09758e9a398b`, linux/amd64.
Тот же pinned Rust base указан ниже. Это snapshot рабочего дерева, не hash коммита;
последующие VM harness/docs правки не объявляются проверенными этим image.
Python Docker guards: **12 PASS**; VM source allowlist допускает Python,
Dockerfile и строго `tests/vm/lab.toml`, но не произвольный TOML, images, keys,
seed disks или runtime JSON. Older protocols ниже — исторические checkpoints.

Это воспроизводимая среда проверки исходников, а не способ установки DutKit.
Она запускает обычный gate: документацию, `cargo fmt --check`, Clippy для всего
workspace/all-targets с `--locked -D warnings`, `cargo test --workspace --locked`.
Gate включает реальные mock HTTP/MCP/сетевые CLI tests и test-only fixtures.
LAN/NAT, SSH, lifecycle и физическое оборудование этим не принимаются.

## Запуск

На машине разработчика нужны Python 3.11+, Git, Docker CLI и доступ к Docker
Engine. Из корня репозитория:

```sh
python3 -B -m unittest discover -s tests/docker -p 'test_*.py'
python3 tests/docker/verify.py
```

Скрипт берёт **рабочие версии отслеживаемых файлов**, а не содержимое HEAD.
Новые файлы этой проверки (`tests/docker/*`, этот документ) и разрешённые новые
Rust-исходники в `crates/` (`*.rs`, `*.sql`, `Cargo.toml`) добавляются автоматически.
Новые Markdown-документы в `doc/`/`.agents/` и Python scripts в `.agents/scripts/`
также входят в snapshot, чтобы новые локальные ссылки и gate helpers не терялись.
Разрешены также Rust-модули `tests/transport_probe/**/*.rs`, на которые ссылаются
workspace integration tests, и Python `tests/clients/**/*.py`; credential/config
артефакты клиентов и произвольные остальные test data не добавляются.
Это включает параллельно разрабатываемые модули/тесты, чтобы не смешивать изменённый
tracked-модуль с отсутствующим новым submodule. Другие untracked-файлы нужно
перечислить явно через `--include PATH`; к ним также применяется allowlist.
Не запускайте snapshot одновременно
с редактированием исходников: атомарный снимок всего рабочего дерева не обещается.

Для предварительного просмотра контекста без Docker:

```sh
python3 tests/docker/verify.py --snapshot-only /tmp/opencode/dutkit-context.tar
tar -tf /tmp/opencode/dutkit-context.tar
```

Разрешены только известные корневые файлы workspace и расширения исходников,
документации и примеров в явно разрешённых деревьях. Symlink запрещён, включая
родительские каталоги. `target/`, `.git/`, `.cargo/`, `.ssh/`, runtime DB, PEM-ключи
и произвольные untracked-файлы не передаются. Содержимое исходников не сканируется
на секреты: не храните credentials в отслеживаемых файлах или явно включённых
исходниках. Скрипт выводит SHA-256 каждого переданного файла и всего tar-контекста
для точного протокола: это **snapshot рабочего дерева, не commit hash**.
Удалённый Docker daemon получает только этот tar-контекст, не весь репозиторий.

## Изоляция и воспроизводимость

- Base image закреплён в `tests/docker/Dockerfile`: `rust:1.88.0-bookworm` и
  OCI index digest
  `sha256:af306cfa71d987911a781c37b59d7d67d934f49684058f96cf72079c3626bfe0`.
  Rust workspace и lockfile остаются исходными; rustfmt/Clippy ставятся при build.
- Загрузка образа, Debian Python и `cargo fetch --locked` требуют сети **при
  сборке**. Debian apt repositories не snapshot-pinned: это не обещание побитово
  идентичного образа. Печатаются версия Docker, image ID и архитектура результата.
- Gate выполняется с `CARGO_NET_OFFLINE=true`, `--network=none`, UID/GID 10001,
  без capabilities, с `no-new-privileges`, лимитами 256 PID / 2 GiB / 2 CPU.
  Loopback внутри контейнера остаётся доступным для локальных transport fixtures;
  внешней сети и доступа к host listeners через localhost нет.
  Proxy env defaults Docker client обнуляются для runtime, включая lowercase.
  Провал скачивания не заменяется доступом к host cache или ослаблением gate.
- `/work` содержит только snapshot и одноразовый `target/`; Cargo cache находится
  внутри образа/контейнера. Нет bind mounts, Docker socket, host credentials,
  устройств, privileged mode, опубликованных портов или host services.
  Стандартные псевдоустройства контейнера Docker остаются доступными.
- Gate использует Git для списка документов. Образ создаёт новый локальный
  Git index без истории/настроек/remote хостового репозитория.
- Контейнер удаляется через `--rm`; временный tar удаляется скриптом. Образ с
  уникальным тегом `dutkit-mock-verify:<uuid>` и Docker build cache сохраняются
  для диагностики. Скрипт не выполняет prune и не удаляет чужие ресурсы.
  Точный напечатанный image tag можно удалить вручную после проверки.
  Образ и контейнер помечаются `org.dutkit.test=mock-verify`, образ также содержит
  label `org.dutkit.snapshot-sha256` с хешем tar-контекста.
- Каждый Docker CLI вызов ограничен 600 s; timeout — ошибка, а не PASS.
  При обрыве CLI проверьте состояние task-owned ресурсов вручную: отмена клиента
  не гарантирует остановку операции daemon; автоматического prune нет.

Docker — только development/test dependency. Даже успешный запуск не доказывает
работу на другой архитектуре, USB/udev, systemd, реальных платах или соответствие
LAN-01/NAT-01–03/COLOC-01–03. Подробнее: [текущее состояние](mock-worker.md).

## Успешный source-build gateway, 2026-12-02

`python3 tests/docker/verify.py`: **PASS**, fmt, Clippy и 216 Rust tests, включая
реальные CLI process ↔ gateway ↔ официальный MCP SDK (Initialize и Discover).
Сборка исходников внутри pinned Rust 1.88.0/bookworm; gate offline, network none,
UID 10001, без host mounts/devices/capabilities. Это не LAN/NAT или ARM-приёмка.

- Snapshot SHA-256: `3c0602ec2b73b196ba4df49f8b4816b32e414027d98f6fea049f338a5f0a7ee7`.
- Image: `dutkit-mock-verify:5acb7a4af56d4ac6abfda9da09fd73ed`.
- Image ID: `sha256:cbcc4fb599d588bb55e013107e066a3fdee778c7498f6ac8c26155df281253ac`, Linux amd64.
- Docker Engine 29.9.3; предыдущий source-build был прерван внешним лимитом
  shell 120 s при fetch. Повтор с отключённым внешним timeout завершился успешно;
  внутренние 600 s limits runner не менялись. Ни тесты, ни ограничения не ослаблены.
- Образ сохранён для диагностики, контейнер `--rm`; чужие ресурсы не удалялись.
- Snapshot предшествует этой документационной актуализации; это не hash коммита.

Ниже — исторические протоколы, не текущее ограничение source-build.

## Ранний протокол 2026-12-02

- `docker version`: клиент и сервер **29.9.3**, API 1.56, Linux amd64; доступ есть.
- `docker pull rust:1.88.0-bookworm`: первая попытка остановлена по timeout 120 s;
  началась загрузка пяти слоёв. Повторная попытка остановлена по timeout 600 s
  (exit 143): два слоя загружены и распакованы, полный образ ещё не получен.
  Проверка через `verify.py` запущена отдельно; окончательный результат ниже.
- Docker gate attempt (ранний snapshot, до завершения параллельных Rust slices):

  ```sh
  python3 tests/docker/verify.py \
    --include crates/dutkit-core/src/storage/leases/inventory.rs \
    --include crates/dutkit-core/src/storage/reconciliation.rs \
    --include crates/dutkit-core/tests/reconciliation.rs
  ```

  SHA-256 переданного tar-контекста:
  `26d3ea783a45d2b76579e4a142e6be7bf0fb95a3bebc55d72cee4ebaa61fe0f6`.
  Это не commit и не финальное состояние дерева. Последующие версии runner
  автоматически включают разрешённые новые Rust-исходники без этих `--include`.
  Сборка остановлена по timeout 900 s (exit 143/SIGTERM), на `FROM`/получении
  base image; три слоя получены, полный образ не получен. Runtime gate
  **не выполнен**. После этого pull/build не повторялись.
- Digest получен из Docker Hub Registry v2 manifest API для этого tag.
  Linux amd64 manifest:
  `sha256:4727898c104ecd2e22d780925832502faee9fe4e70581b8572af081370b315a0`.
- Host `python3 .agents/scripts/check.py`: PASS (документация, fmt, Clippy,
  все Rust tests раннего рабочего дерева). Повторный запуск во время параллельного
  редактирования остановился на fmt в чужих Rust slices; эти файлы не исправлялись
  данной задачей. Это отдельно от Docker-результата и не финальная приёмка дерева.
- `python3 -B -m unittest discover -s tests/docker -p 'test_*.py'`: PASS,
  7 тестов: allowlist, разрешённые untracked-исходники, symlink/metadata и стабильный
  tar, совпадение digest, изоляция runtime command, остановка при build failure,
  CLI rejection секретного пути до обращения к Docker/записи tar.
  Эти unit tests не подменяют запуск реального Docker gate.

## Runtime-проверка до исправления startup ownership

После исправления concurrent auth admission и добавления native Rust PTY:

```sh
python3 tests/docker/runtime.py
```

**PASS: 160 Rust tests, 21 test executables**, плюс CLI help и JSON config validate.
Включены 9 настоящих loopback HTTP/официальных rmcp SDK tests и виртуальная PTY;
внешний MCP-клиент, продуктовый `/api/v1` и SSH/NAT этим не проверяются.
Python внутри cached image отсутствует: PTY-тест использует native safe Rust,
а не отключён или пропущен ради container PASS.

- Report: `/tmp/opencode/dutkit-runtime-n_zc8ksl/report.json`;
  log: `/tmp/opencode/dutkit-runtime-n_zc8ksl/runtime.log`.
- Source snapshot SHA-256:
  `93c694acad279c9276f0fbfbab4089408d338bed8c9753b60051b9e646b6ffb9`.
- Runtime tar SHA-256:
  `27c3a275a217bca9ec5c9224fb90b04783e014790f4f09e0ae3bea9443b837b1`.
- Cached image ID:
  `sha256:8a8dfe5b70f81bddb081ca4abfdc699a47d0567f2fe4f74209de0448b95a71d5`;
  Linux amd64, glibc 2.41, UID/GID 10001, exit 0, OOMKilled=false.
- Network none, no host mounts/devices/socket/capabilities; owned container удалён.
  `docker ps -a --filter label=org.dutkit.test` после проверки пуст;
  task-labelled images также отсутствуют. Чужие образы не менялись и не удалялись.
- `python3 -B -m unittest discover -s tests/docker -p 'test_*.py'`: PASS, 9 tests.
- Финальный host gate `python3 .agents/scripts/check.py`: PASS, 160 Rust tests;
  `cargo build --workspace --release --locked`: PASS.

Это **host compilation + isolated Docker execution**, не успешная Docker
source-build/gate. Последний по-прежнему ограничен неуспешной загрузкой базового
образа; повторов pull ради скрытого обхода ошибки не выполнялось. Hashes относятся
к неизменяемому рабочему snapshot, а не к более поздним документационным коммитам.

## Финальная runtime-проверка после startup ownership fix

Повторный host gate выявил pre-existing гонку: оба SQLite startup могли получить
BUSY. Сохранены исходные критерии, добавлен отдельный Linux ownership sidecar и
subprocess-проверка сохранности SQLite POSIX locks; см. [подробности](storage-ownership.md).

Повтор `python3 tests/docker/runtime.py`: **PASS: 163 tests / 21 executables**, плюс
обе CLI smoke-команды. Host `python3 .agents/scripts/check.py` и release build
также PASS. 20 прогонов startup test проверили 640 fresh/existing конкурентных пар
без повторов неуспешной попытки. Полный suite safety_journal теперь 24 tests.

- Финальные report/log: `/tmp/opencode/dutkit-runtime-gkx9zm7c/`.
- Source snapshot SHA-256:
  `2f8424509a563c4296327536b6f1a0dcee568821c880102f3f647929e4653f8e`.
- Runtime tar SHA-256:
  `d175b37c6a980211225424b30fdf0e04aa4c1e8c0873f07363229798024025ce`.
- Тот же cached base ID, non-root/no capabilities/network none/no host mounts,
  exit 0. Owned container удалён; task-labelled контейнеров не осталось.

Это по-прежнему host build + container runtime, **не Docker source-build** и не
LAN/NAT, product transport или target-host hardware acceptance.

## Независимый cached-image runtime fallback

```sh
python3 -B tests/docker/runtime.py
```

Это **runtime portability smoke host-built binaries**, не воспроизводимая сборка
из исходников внутри Docker и не замена `python3 .agents/scripts/check.py`.
Скрипт не вызывает `docker pull` или package manager и использует только заранее
имеющийся image ID (не изменяет shared tags):

`sha256:8a8dfe5b70f81bddb081ca4abfdc699a47d0567f2fe4f74209de0448b95a71d5`

Это cached Arch Linux base-devel, Linux/amd64. В отдельном labeled throwaway
контейнере проверены `uname -m`, `ldd --version`, `command -v python3`,
`python3 --version`, `command -v tar`, `id`: x86_64, glibc **2.41**, tar есть,
Python отсутствует. Python нужен только host-side runner, не этому контейнеру.
Никакие зависимости на хосте или в образе не устанавливались.

Runner создаёт allowlisted snapshot в собственном каталоге `/tmp/opencode/`,
собирает его на хосте в отдельном `CARGO_TARGET_DIR`, **offline/locked**:

```sh
cargo test --workspace --locked --offline --no-run --message-format=json
cargo build --workspace --bins --locked --offline --message-format=json
```

Новые модули `tests/transport_probe/**/*.rs` также входят в snapshot; другие
произвольные test data не добавляются. Cargo JSON определяет точные исполняемые
файлы, а не glob всего `target/`. В контейнер передаётся tar только исходников,
выбранных test executables, product binaries и runner shell. Host `target/`,
Cargo registry, `.git`, runtime DB и secrets не передаются. Source snapshot и
каждый executable хешируются SHA-256; это provenance рабочего snapshot, не commit.

Пути snapshot/артефактов сохраняются **точно как при host build** для compile-time
`CARGO_MANIFEST_DIR` и `CARGO_BIN_EXE_dutkit`. В tar создаётся writable snapshot
`target/` для временных БД тестов; все переданные файлы/каталоги принадлежат 10001.
Данные копируются `docker cp --archive` в собственный контейнер, а не монтируются.
Контейнер создаётся по image ID с `--pull=never`, `--network=none`, UID/GID 10001,
`--cap-drop=ALL`, `no-new-privileges`, теми же PID/memory/CPU limits и обнулёнными
proxy defaults. Mounts/devices/socket/host network/ports/privileged mode нет.
Удаляется только точный созданный runner контейнер; shared image сохраняется.
Host artifacts, `report.json`, build JSONL и `runtime.log` сохраняются в собственном
напечатанном каталоге. Глобального prune или удаления чужих ресурсов нет.

### Реально выполнено 2026-12-02

- `python3 -B -m unittest discover -s tests/docker -p 'test_*.py'`: **PASS**, 9 tests
  (7 source-runner + 2 runtime payload/artifact boundary tests).
- `python3 -B tests/docker/runtime.py`: **PASS**, container exit 0, OOMKilled false.
  Docker 29.9.3; Rust host compiler **1.88.0**, x86_64-unknown-linux-gnu.
- Source snapshot SHA-256:
  `598b92e8f0532b05a815ee6f591b96fb51c710346ab74ada6feb383070438af3`.
- Runtime payload SHA-256:
  `ccce36bda0f894b36d5805f3d79fd38569618f35d8c5621cda938fdb86c7822f`.
- CLI executable SHA-256:
  `b7c97a481bfa1396981275cb47f527a810e06692bf3ff701018d771f45786b6e`.
- Все hashes исходников/19 test executables/2 binaries и container state:
  `/tmp/opencode/dutkit-runtime-fh03a7vu/report.json`.
  Точный вывод всех test cases и CLI:
  `/tmp/opencode/dutkit-runtime-fh03a7vu/runtime.log`.
- **146 Rust tests**, 19 test executables, 0 failures/ignored; дополнительно
  `dutkit --help` и `dutkit --output json config validate --file config/lab.example.yaml`
  (3 devices / 2 physical groups). Четыре из 19 harness binaries содержат 0 tests.

| Suite | Passed |
|---|---:|
| auth integration | 6 |
| authenticated_worker | 6 |
| CLI config_validate | 4 |
| protocol contract | 6 |
| core unit | 1 |
| daemon unit (auth + worker) | 12 |
| foundation | 11 |
| group_leases | 28 |
| hardware mock | 3 |
| mock_worker | 17 |
| core reconciliation | 10 |
| daemon reconciliation | 7 |
| resource_model | 7 |
| safety_journal | 21 |
| test-only transport_probe | 7 |

Ожидаемые caught panic сообщения fault-injection tests есть в логе, но failures
нет. Source snapshot сделан до окончательного объединения параллельных изменений:
последующие transport/другие tests потребуют нового запуска, не переноса этого PASS.

Не выполнялись внутри fallback: fmt, Clippy, documentation gate, doctests,
release build, Docker source-build, другой libc/architecture, LAN/NAT/SSH,
реальное железо/udev/systemd или продуктовый сетевой сервис. Loopback-only
test fixture с SDK не является завершённым production HTTP/MCP endpoint или PoC.
## Итоговый software/mock source gate, 2026-12-02

`python3 tests/docker/verify.py`: **PASS**, fmt, workspace all-target Clippy
`-D warnings`, **343 Rust tests**, locked dependencies; source build внутри Docker.
Base: `rust:1.88.0-bookworm@sha256:af306cfa71d987911a781c37b59d7d67d934f49684058f96cf72079c3626bfe0`.
Snapshot SHA-256: `96cc7431de48abd0cac85df1a40bf82625203889778adb4463eadedba0e06273`.
Image: `dutkit-mock-verify:40c4d8b49e6e44fcbfee0d0abe763675`, immutable
`sha256:24b1f2414f6b5533ee72a4bb04151d407a3bcd2a13ef2bbf6122f3263b186ad3`, linux/amd64.

Этот snapshot включает итоговый Rust product code, но предшествует последней
regression/fix publication scanner и итоговым evidence-only правкам. После них
native gate и Python suites проверяются отдельно; не выдавать snapshot за hash
последующего коммита. Python Docker safety suite: **11 PASS**.

Release PoC и настоящие клиенты проверены отдельно, см.
[client acceptance](client-acceptance.md); семь transport-сценариев с release
бинарными файлами — в [topology acceptance](topology-acceptance.md).
Старые протоколы ниже сохранены как исторические и не описывают текущий scope.
