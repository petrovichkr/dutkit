# Локальный operator socket для mock recovery

Это продолжение принятой процедуры ADR 0003/0006, не remote unlock и не
подтверждение физического safe stop. Endpoint отсутствует в HTTP/MCP/OpenAPI.

Daemon включает его только по явному `serve --operator-policy /private/operators.json`.
Файл — strict JSON версии 1, regular, 0600, effective UID, без symlinks/hardlinks:

```json
{"schema_version":1,"operator_uids":[1000]}
```

UID в примере условный: администратор задаёт собственный явный список. Ни root,
ни daemon UID автоматически не допускаются. Policy перечитывается вне async
executor перед каждым запросом, а непосредственно перед применением — ещё раз
в serialized worker turn. Invalid/unreadable policy закрывает доступ. Проверка
и применение держат read-lock одного поколения policy; admission не даёт прав
для будущего выполнения. Уже открытое соединение не сохраняет отозванный доступ.

Socket — фиксированный `operator.sock` в private runtime directory 0700, mode 0600.
Peer UID берётся через kernel Unix peer credentials, никогда из JSON. Этот первый
режим ограничен процессами того же effective UID и явно допущенным root, если тот
может пройти файловые ограничения; список UID сам по себе не даёт права прохода
через 0700/0600. Cross-UID deployment/ACL не настроен автоматически.

Существующий pathname (даже stale socket) не удаляется при bind. На штатном
shutdown удаляется только inode созданного endpoint; заменённый чужой файл
сохраняется. Private directory удерживается через FD. После crash stale endpoint
требует явного административного осмотра, не автоматического unlink.

## План и подтверждение

Локальная CLI-команда:

```sh
dutkit operator reconcile bench-board-01 --socket /absolute/private/runtime/operator.sock
```

Она проверяет private socket и UID сервера, показывает безопасный JSON immutable
плана в stderr и требует на терминале точную строку `reconcile GROUP revision REV`.
Нет `--yes`, pipe/non-TTY approval или удалённого подтверждения. Отказ не меняет
блокировку. Обычные сетевые команды остаются noninteractive.

Один connection хранит максимум один план, привязанный к peer UID и server-local
snapshot; TTL 60 секунд проверяется перед apply, включая ожидание в очереди.
Новый prepare заменяет старый план. Confirm/reject потребляет план однократно;
неверная явная confirmation также его потребляет. Соединения/frames ограничены
16 / 4096 bytes; idle timeout 120 секунд, не более 128 запросов на connection.
Повторная отправка после потерянного результата не выполняется.

Worker сам проверяет точный epoch/group/revision, отсутствие queued/running jobs,
остановку и identity всех mock adapters. Только затем выполняется durable
reconciliation вместе с audit principal `unix-uid-N` и approval reference.
Предыдущая job остаётся `outcome_unknown`: recovery не объявляет её успешной.

Ни произвольный plan body, ни asserted UID/owner/role, ни stop evidence не
десериализуются из запроса. Unknown fields отвергаются. После restart нужен новый
план; callback не выдаётся клиенту. Timeout apply означает `OUTCOME_UNKNOWN`,
не разрешение повторить mutation.

## Проверки и границы

`crates/dutkitd/tests/operator_socket.rs` проверяет реальный Unix socket, kernel
peer UID, mode, exact-plan/replay, отзыв policy при открытом connection, fail-closed
reload, сохранение чужого файла и audit. Дополнительный unit test проверяет
reload непосредственно перед финальным callback. CLI non-TTY отказ проверяется
отдельно. Точные полные gate/Docker результаты фиксируются после интеграции.

Физические adapters, cross-UID/ACL deployment, systemd и power-loss durability
этими тестами не подтверждены. Socket не реализует stage-F approval для flash/reset/power.

## Восстановление именованного стенда (TOML v2, mock)

Если демон перезапущен с открытым UART и не успел записать подтверждение
остановки, новая аренда стенда отклоняется с `OUTCOME_UNKNOWN`. Запустите
демон с прежним runtime и явно заданной `--operator-policy`. На gateway выполните:

```sh
dutkit operator reconcile --stand uart-stand --socket /absolute/private/runtime/operator.sock
```

Проверьте показанные стенд, прежнюю аренду, участников и независимые групповые
блокировки. Подтвердите в терминале точную строку с именем стенда, epoch и
ревизией только для нужного плана. Шлюз сам проверяет остановку всех участников;
неполные сведения или устаревший план не дают снять блокировку. После успеха
можно запросить **новую** аренду. Старая не возобновляется, неизвестный исход
job не становится успешным, а независимая блокировка группы всё ещё требует
собственной проверки. Формат SQLite и удалённые API не менялись.
