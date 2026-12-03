# Ограниченная основа managed-file lifecycle

Это программный срез E2 в `dutkit_core::lifecycle`, **не завершённый этап E2**
и не установка DutKit на хост. Проверки используют только временные каталоги.
CLI умеет review и подтверждённое применение **только private managed files**.
Службы, SSH, packages, executors, устройства, runtime SQLite, скачивание
и запуск бинарников сюда не входят. Срез не выбирает источник доверия релизов,
не проверяет подпись релиза и не реализует обновление исполняемого продукта.
SHA-256 здесь — контроль изменений собственных файлов, не доказательство
подлинности релиза. Целевая Debian 13 сама по себе не разрешает host operations.

## Локальный API и подтверждение

- `DesiredFile::new(relative_name, bytes)` задаёт только конфигурационный или
  тестовый файл; вызывающая сторона не должна передавать credentials/секреты,
  базы, журналы или пользовательские данные для последующего удаления.
- `plan_setup(root, files, version)` читает состояние и возвращает immutable
  `ManagedPlan`. Не создаёт root, не меняет permissions, не принимает чужой файл
  во владение — даже если содержимое уже совпадает. Повторный неизменный setup
  даёт `is_noop() == true`; иной состав требует явного upgrade.
- `plan.root()`, `plan.digest()` и `plan.review()` дают каталог, SHA-256 плана
  и имена/контрольные суммы до и после. Содержимое файлов не попадает в review;
  `contents_after(name)` позволяет доверенному local caller отдельно показать
  точные новые bytes без файлового I/O.
  План содержит конкретные bytes внутри процесса, без serde-входа и публичных
  mutable fields. Он привязан к пути, inode каталога, рекурсивному снимку всех
  файлов и каталогов (включая чужие и пустые), и точному набору изменений.
- `apply_plan(&plan, Some(LocalApproval::for_plan(&plan)))` применяет именно
  этот план. `None` или approval другого плана дают `Declined` до записи.
  Конструктор — **утверждение доверенного локального caller о review**, а не
  криптографическое доказательство присутствия человека. Удалённые HTTP/MCP
  handlers не должны создавать approval и получать этот API. Это не `--yes`.
- `inspect(root)` возвращает version, owned names, drift и recovery flag.
  Неизвестные/повреждённые manifest или небезопасные файлы дают ошибку; это не
  здоровое состояние. Drift содержимого/режима owned файла блокирует изменения.
- `plan_upgrade(root, files, version)` требует существующую чистую установку;
  сохраняет один предыдущий manifest и bytes owned файлов в private backup.
  Удаляет только прежние owned файлы, отсутствующие в новом desired наборе.
  Неизменный upgrade не затирает предыдущий backup.
- `plan_rollback(root)` восстанавливает этот предыдущий набор и удаляет backup
  только при совпадении текущего managed состояния. Чужой файл на пути прежнего
  owned файла — конфликт, даже при совпадающем содержимом. Повторный rollback
  без backup не реализует toggle и отказывается.
- `plan_uninstall(root)` удаляет только неизменные owned файлы, manifest и
  проверенный backup. Не удаляет root, никакие вложенные каталоги (даже пустые),
  сторонние файлы и системные зависимости.
  Это не политика удаления пользовательских данных настоящей установки.

Планирование и обычные отказы не пишут файлы. Перед первой записью application
повторно сверяет полный snapshot; добавление, замена, chmod или изменение файла
после планирования дают `StalePlan` либо fail-closed ошибку небезопасного дерева.
Metadata включает inode, UID, mode, size, mtime/ctime с наносекундами и SHA-256
файлов; directory stamps входят в deterministic snapshot, включая пустые
каталоги. Atime не является drift.

## Файловая граница

Linux-only; на других платформах API возвращает `Unsupported`. Требуется
доступный procfs для перечисления retained directory FD. Root должен уже
существовать, принадлежать effective UID и иметь **ровно 0700**; библиотека
никогда не создаёт его и не исправляет permissions чужих файлов.

Путь root открывается покомпонентно через rustix `openat` с `NOFOLLOW`;
недоверенные/writable ancestors отвергаются, кроме root-owned sticky каталога
вроде `/tmp`. Все последующие чтения/записи/unlink/rename привязаны к retained
FD. В supplied root разрешены обычные файлы текущего UID с одним hard link и
**заранее существующие** каталоги текущего UID с ровно 0700. Все каталоги дерева
проверяются, даже если desired files в них не записываются. Symlink, hardlink
файла, FIFO, socket, каталог с чужим UID/неверным mode или другой filesystem
блокируют операции, но не удаляются. Повторный directory inode в дереве также
отвергается. Это намеренно более узкая граница, чем файловая система хоста.

Relative paths могут содержать до четырёх компонентов-каталогов и одно имя
файла, например `systemd/foo.service` и `sshd/foo.conf`. Каждый компонент —
до 128 ASCII bytes: буквы, цифры, пробел, `-`, `_`, `.`; начальная точка
запрещена **в каждом компоненте**. Absolute paths, `..`, `.`, пустые компоненты,
повторный/trailing separator и metadata names в desired files не принимаются.
Прежние одноимённые файлы поддерживаются без переименования/flattening.
Root также не допускает `..`/symlink components. Version — непустой короткий
идентификатор из букв/цифр и `._-+`, не URL и не bearer.

Ни library, ни managed CLI не создают каталогов и не меняют их permissions:
вызывающая сторона заранее предоставляет существующий private root и нужные
private parents. Отсутствующий parent или directory вместо file leaf — отказ
плана до записи. Metadata разрешена **только в root**: вложенные manifest,
backup, pending/temp names блокируют всё дерево, а private managed ancestor
блокирует использование его подкаталога как отдельного root. Пересекающиеся
установки не принимаются во владение.

Owned файлы, `.dutkit-manifest.json`, `.dutkit-backup.json`,
`.dutkit-pending.json` и `.dutkit-write.tmp` создаются exclusive с mode 0600;
mode фиксируется через descriptor только для нового собственного файла.
Manifest schema 1 содержит только version и map `relative path -> SHA-256`.
Backup schema 1 содержит прежний manifest и bytes его файлов; digests
проверяются до применения. JSON отвергает неизвестные struct fields.
Manifest, backup и journal сохраняют schema 1 без новых полей: старые flat keys
и новые строгие relative paths поддерживаются одним reader, миграции нет.
Metadata authoritative только внутри доверенного private root: контрольные
суммы не защищают от владельца UID, намеренно переписывающего сам manifest.

Пределы: 64 desired файла, суммарно до 256 KiB desired bytes, 1 MiB на чтение
одного файла/JSON, 8 MiB на snapshot, не более 16 вложенных каталогов и глубина
каталогов не более 4. Union старых, новых и чужих файлов и каталогов должен
оставлять место для journal/temp в пределе 128 entries (root не считается).
План консервативно резервирует byte budget для journal, роста файлов и самого
большого replacement temp до первой записи. JSON-представление
плана/backup/journal также ограничено 1 MiB, поэтому эффективный byte budget
зависит от содержимого. Превышение отвергается до записи.

## Ошибки, durable marker и recovery

До повторной проверки snapshot application берёт nonblocking exclusive Linux
`flock` на retained root directory FD. Он удерживается через все записи,
финальную проверку и удаление/fsync marker. При штатном завершении операция
явно снимает lock: временная копия FD, унаследованная до `exec`, его больше
не удерживает. При аварийном завершении lock освобождается после закрытия
последней ссылки на FD; незавершённое применение по-прежнему блокирует journal.
Sidecar/lock-файл не создаётся, root mtime не меняется из-за lock.
Отказ/планирование не создают файлов для синхронизации.
Занятый или недоступный lock даёт `NeedsRecovery` до записи, без ожидания.

Перед изменениями exclusive создаётся и fsync-ится `.dutkit-pending.json` с
before/after bytes. Это durable record для interruption, **не live-writer lock**.
Backup записывается до замены managed файлов. Новые файлы создаются exclusive;
замена существующего файла, включая manifest, использует exclusive private
temp **в root**, file fsync, FD-relative rename в проверенный parent и fsync
destination parent и root. Cross-device/другая ошибка rename не вызывает
copy fallback или повторный side effect, а оставляет `NeedsRecovery`.
После всех действий проверяются
результирующие bytes/modes, затем удаляется marker и fsync-ится каталог.
Эти служебные journal/temp действия подразумеваются application API и не
являются отдельными desired файлами в `review()`.

**Это не глобальная транзакция.** Между действиями возможны partial writes,
в том числе незавершённое создание нового файла. После начала записи ошибка
возвращает `NeedsRecovery`; обычные setup/upgrade/uninstall/rollback при marker
или temp отказываются. Нельзя автоматически повторять прежний план.

`plan_recovery(root)` сначала берёт такой же nonblocking directory lock и
отказывается, пока cooperating writer ещё жив и держит его. Только оставшийся
после writer marker может стать основанием recovery review. Функция строит
отдельный digest-bound план возврата к состоянию
до interrupted application, только если каждый затронутый путь всё ещё
отсутствует либо совпадает со своим recorded before/after и имеет mode 0600.
Unknown bytes/foreign collision не перезаписываются. Recovery также требует
локальное подтверждение; recovery application заново берёт directory lock,
сверяет snapshot и удаляет marker лишь после проверенного возврата.
Повторная interruption recovery остаётся распознаваемой исходным journal.
Наличие temp, повреждённого journal или partial file с неизвестными bytes
требует ручного локального review: автоматического удаления/«adoption» нет.

Внешнее изменение **до** применения проверяется до первой записи; дальнейшие
шаги повторно проверяют ожидаемые bytes. Parent descriptors первого полного
snapshot удерживаются до конца application: каждый дальнейший walk и каждая
запись сверяют directory identity/mode, не принимая replacement parent даже
при совпадающем содержимом. Собственные записи закономерно меняют parent mtime;
после начальной проверки полного snapshot это не вызывает ложный `StalePlan`.
Граница private UID не защищает от
враждебного concurrent writer того же UID между проверкой и rename/unlink.
Необходимо исключительное локальное администрирование root; advisory directory
`flock` сериализует только cooperating callers, включая normal/recovery apply.
Это не блокировка любых операций файловой системы того же UID.
Power-loss/filesystem-fault durability на реальном хосте не проверена.
Process-crash проверка ниже не заменяет её. В частности, ошибка fsync после
unlink marker не доказывает его сохранность после power loss. Не выдавать
этот протокол за доказанный transactional installer.

## Проверки и дальнейшая интеграция

`crates/dutkit-core/tests/lifecycle.rs` проверяет decline, точную привязку
approval, idempotency, stale snapshots, чужой идентичный файл, drift, строгие
paths/root/links/modes, backup, rollback, uninstall и corrupt metadata до
записи. Unit tests моделируют остановку на границе между journal и действиями,
partial application и отказ recovery при неизвестных bytes. Это не fault
injection реального disk I/O, не VM/systemd acceptance и не hardware test.
Отдельные concurrency regressions удерживают настоящий OS directory flock в
одном потоке и вызывают normal apply, recovery planning и recovery apply в
другом: все отказываются без записи, затем после закрытия lock FD application
и recovery проходят. Проверен Linux lock на RDONLY directory FD без sidecar;
это не доказательство работы на любой сетевой/необычной файловой системе.

`crates/dutkit-core/tests/lifecycle_nested.rs` дополнительно проверяет private
`systemd/foo.service` / `sshd/foo.conf`: setup/no-op/upgrade/schema-1 backup/
rollback/uninstall с сохранением чужих файлов и всех каталогов; восстановление
созданных, заменённых и удалённых nested leaves; forbidden paths/metadata,
missing parents, symlink/hardlink/socket, directory mode, ancestor/descendant
managed overlap, пустые каталоги и replacement parent после review, depth/
folder/entry/byte bounds. Unit tests отдельно проверяют replacement parent между
собственными записями (включая сохранение одинаковых bytes) и recovery на границе
entry budget. Directory creation/removal используется только для подготовки
изолированных тестов, не как действие lifecycle library.

TDD checkpoints nested-среза: `9a75aa0` — initial nested setup test скомпилирован
и упал с `Conflict` до поддержки каталогов; `dd7d787` — после первого minimal
fix оставались два воспроизводимых отказа assertions для ancestor overlap и
резерва 8 MiB transient budget. После исправления:
`cargo test -p dutkit-core --locked` — 149 PASS (12 nested integration, 12 прежних
flat integration, 6 lifecycle unit tests и остальные core tests);
`cargo clippy -p dutkit-core --all-targets --locked -- -D warnings` — PASS.
Coverage-процент не измерялся; эти тесты не доказывают 80% coverage,
mount namespace/fault-injection или power-loss безопасность.

CLI-слой с локальным exact-digest подтверждением описан ниже.
Host service actions, создание/удаление каталогов, миграции БД, release provenance,
подписи, политика credentials/user-data и power-loss acceptance остаются
отдельными задачами. Этот срез не расширяет разрешение на хостовые операции.

### Actual process-crash acceptance в private root

Unit tests `lifecycle::tests::process_crash_*` запускают текущий Rust test
executable через `--exact lifecycle::tests::process_crash_child --test-threads=1`
с очищенным environment и только private test root/phase. Helper без test
sentinel просто возвращается; ignored tests не добавлены. Два `cfg(test)`
checkpoint в **настоящем `apply_plan`** вызывают `std::process::exit(73)` после
создания/fsync pending marker и после первой завершённой nested owned записи.
Rust destructors, включая retained directory FD, не выполняются. В production
build отсутствуют callback и environment-controlled crash trigger.

Parent проверяет exit 73, сохранённый schema-1 marker, отсутствие temp и
повторный захват настоящего directory `flock`: lock освобождён ядром после
завершения child, а не через Rust Drop. Обычные setup/upgrade/rollback/uninstall
при marker отказываются; recovery review без approval не пишет, exact-plan
`LocalApproval` восстанавливает исходные owned bytes, manifest и **точный прежний
backup** (включая его SHA-256). Повторное применение старого recovery plan
отвергается, а новый recovery без marker не строится; обычный setup снова no-op.
Дополнительный child обрывает сам recovery после nested restore: исходный journal
сохраняется, следующий явно подтверждённый recovery завершается. Unknown binary
bytes или mode drift после crash дают Conflict без перезаписи; чужие binary files,
private directories и пустой каталог сохраняются.

Проверки: `cargo test -p dutkit-core --locked` — 153 PASS, 0 ignored;
`cargo clippy -p dutkit-core --all-targets --locked -- -D warnings` — PASS.
Четыре новых test entrypoints включают один child helper и три parent tests,
вместе выполняющие шесть реальных child process exits. Первоначальный тестовый
assertion ошибочно требовал непустой file review даже до первой записи; он
исправлен: marker-only cleanup всё равно требует approval и не является no-op.
Это не найденный production defect и не искусственный RED/GREEN feature fix.
Проверка не моделирует power loss, потерю page cache, отказ fsync/накопителя,
SIGKILL внутри write/rename, host services или физическое оборудование.

## Private-file CLI: plan и подтверждённое apply

`crates/dutkit/src/managed_cli.rs` предоставляет `ManagedCommand` (clap
subcommand), `review(&ManagedCommand)` и
`run(&ManagedCommand, output_json: bool) -> u8` (async). Все чтения файлов,
планирование, чтение terminal approval и application в `run` выполняются через
`spawn_blocking`, не на async executor. `review` — строго read-only синхронный
embedding/test API: передача apply-режима ему даёт отказ, а не применение.
Ни один из этих API не является remote handler.

Контракт интеграции под `dutkit managed`:

```text
managed inspect --root ROOT
managed setup --root ROOT --bundle BUNDLE.toml --plan
managed upgrade --root ROOT --bundle BUNDLE.toml --plan
managed rollback --root ROOT --plan
managed uninstall --root ROOT --plan
managed recover --root ROOT --plan
```

Для setup/upgrade/rollback/uninstall/recover требуется **ровно один** режим:
`--plan` либо `--apply`. Plan остаётся неинтерактивным и read-only; `--apply`
не является безусловным подтверждением. Inspect всегда read-only. Top-level
dispatch подключён под `dutkit managed`; CLI integration tests запускают
настоящий бинарник, а helper tests дополнительно проверяют сам модуль.

Apply требует, чтобы **и stdin, и stderr были TTY**. Иначе exit 2 со статической
ошибкой `INTERACTIVE_REQUIRED` происходит до чтения bundle/построения плана и
до файловых записей. В stderr выводится JSON metadata review: точный absolute
UTF-8 root (JSON-escaped), SHA-256 конкретного плана, paths/контрольные суммы/
byte counts изменений. Содержимое конфигов/backup не показывается. Non-UTF-8
root отвергается вместо неоднозначного отображения через replacement characters.

После review требуется ввести **ровно 64 символа показанного plan_digest** и
Enter. Нет trimming, `yes`, argv approval или pipe approval. Неверный digest,
пробелы, избыточная длина, EOF или ошибка terminal I/O дают exit 7/`DECLINED`
без файловых изменений. Input ограничен 66 bytes. `--yes`, `--approval`,
`--digest`, commands/scripts/source URLs и сетевые источники не принимаются.

Только после точного совпадения CLI вызывает
`apply_plan(&plan, Some(LocalApproval::for_plan(&plan)))` с **тем же immutable
планом из памяти**, который был показан. Bundle не перечитывается и новый план
после ввода не строится. Core берёт directory lock и заново проверяет snapshot;
внешние изменения root между review и подтверждением дают `STALE_PLAN` до
первой записи. На время ожидания ввода directory lock не удерживается: другие
cooperating applications могут завершиться, после чего старый план откажет.

Неизвестный/отсутствующий root не создаётся. Нет implicit root,
неявного создания вложенных каталогов, исправления permissions или усечения
путей шаблонов топологии до flat filenames. Эта группа независима от
`setup --topology ... --plan`; nested paths лишь закрывают совместимость private
config files с generated templates, а не устанавливают systemd/SSH на хост.

Bundle — отдельный **локальный TOML** документ, не основной lab/topology config,
не JSON fallback и не release manifest:

```toml
schema_version = 1
version = "config-v1"

[[files]]
path = "example.toml"
content = '''
enabled = true
'''
```

Чтение bundle использует `dutkit_core::protected_file::read_private_file`:
regular file текущего UID, ровно 0600, один hard link, без symlinks и небезопасных
ancestor directories, не более 1 MiB. `lifecycle::parse_bundle(&[u8])` использует
уже имеющийся core TOML parser: schema 1, строгие unknown-field checks на обоих
уровнях, UTF-8 literal content, проверка имён/version, дубликатов, не более 64
файлов и 256 KiB суммарного content. JSON/URL/путь файла-источника вместо content
не интерпретируются как инструкции. Текст `content` никогда не исполняется.

Вывод `--output json` — одна JSON-запись; text mode — тот же metadata review
в pretty JSON. Setup/upgrade/rollback/uninstall/recover возвращают
`scope: private_managed_files`, `application_available: true`, точный root,
`plan_digest`, `noop`, `file_count`, список paths/SHA-256/byte counts и
`release_authenticity_verified: false`. `applied: false` означает plan/review;
`applied: true` появляется только после успешного возврата core `apply_plan`,
включая явно подтверждённый no-op. Inspection возвращает version, owned names,
drift и recovery flag, всегда `applied: false`. Raw content, backup bytes, credentials,
parser context и произвольные argv в diagnostics не выводятся. Отдельной опции
показа content в этом CLI-срезе нет; `contents_after` остаётся локальным core API.

Exit codes helpers: 0 — review либо подтверждённый private-file apply завершён
(смотреть `applied`, это не service health), 2 — invalid/unsafe/non-TTY input,
4 — conflict/stale/recovery required, 7 — approval declined/unavailable,
1 — worker/output error.
Ошибки имеют статические messages и `retryable: false`; диагностический текст
идёт в stderr, structured JSON — в stdout. Отсутствие доверия к release не
обходится названием `managed upgrade`: это только managed config/test files.
В режиме apply это только подтверждённая замена собственных private config/test
files с backup, не обновление доверенного исполняемого релиза.

## Проверенное interactive поведение

`crates/dutkit/tests/managed_cli.rs` использует Python standard library `pty`
без участия пользователя: реальный `dutkit` получает owned virtual-terminal
stdin/stderr и отдельный JSON stdout. Проверяются setup → upgrade → rollback →
uninstall с сохранением чужого файла, recover оставшегося pending marker,
неверный digest/пробел/избыточная длина/EOF, stale root после review, обязательность
обоих TTY endpoints и JSON-escaping root с кавычкой/newline. Изменение bundle
после review подтверждает, что применяются только первоначально показанные bytes.
Это не PTY физического устройства, не host-service lifecycle и не проверка
power-loss. Ошибка I/O **после начала** core apply всё ещё может означать partial
writes/`NeedsRecovery`; ошибку вывода stdout после применения нельзя считать
откатом. Не повторять application автоматически — сначала inspect/recovery review.
