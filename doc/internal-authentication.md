# Внутренняя актуальность авторизации

Это обратимая in-process основа B1/B2, **не выбранная модель provisioning**.
Bearer token, формат credential-файла, OAuth, сроки действия и поддерживаемые
MCP-клиенты этим не определяются. Нет аутентифицирующего сетевого endpoint.

`CredentialAuthority` выдаёт непрозрачный локальный handle с principal/ролью,
меняет роль или отзывает handle. Эти функции принадлежат доверенной оркестрации,
не transport handlers. Handle нельзя создать из JSON, principal или lease ID.
Другой authority не может использовать/изменять его; Debug редактируется.

`MockWorker::start_authenticated` закрепляет один authority. Созданный владельцем
`AuthenticatedClient` привязан к одному credential и не принимает AccessContext,
owner, роль или authority в вызове. Через него доступны inventory, leases,
внутреннее fixture read и jobs, но нет MockControl/reconciliation/completion.
Старый `MockClient` с явно заданным контекстом оставлен для доверенных локальных
тестов; **его нельзя передавать будущим HTTP/MCP handlers**.

Перед admission создаётся ticket с текущим поколением. В worker повторно
проверяются существование credential и поколение до обращения к core/адаптеру.
Смена роли, в том числе туда и обратно, аннулирует старые queued tickets; новый
ticket получает текущую роль. Отзыв запрещает и старые, и новые tickets.
Principal определяется authority, request_id служит только корреляцией.

Read-lock authority удерживается в течение ограниченного синхронного mock-turn
включая policy/lease/dispatch/settlement. Отзыв линеаризуется до или после turn:
он не может завершиться между проверкой и dispatch. Он **не останавливает уже
начатую операцию**. Здесь нет await или фонового I/O; callbacks не могут повторно
войти в blocking authority APIs. Отзыв/смена роли требуют exclusive write-lock.
Panic/poison и переполнение generation закрывают доступ. Reader panic помечается
отдельным poisoned-флагом: стандартный RwLock сам от reader panic не отравляется.

Admission на async-клиенте использует try_read и может идти одновременно с
dispatch другого запроса. Поэтому нормальная конкуренция acquire доходит до
core и возвращает BUSY, а не случайный отказ auth-lock. Contended writer/poisoned
authority возвращает Unavailable без блокирования executor и без admission.
Управляющие issue/revoke/change_role используют синхронный write-lock: будущий daemon не должен
вызывать их на executor при активном worker; требуется выделенный blocking/local
control путь. Эта простая схема не переносится автоматически на долгий UART I/O.

Проверки включают два детерминированных queued revoke/downgrade сценария с
барьерами, отсутствие нового job/I/O после отказа, невозможность подмены owner,
чужие lease/job, authority mismatch, poison и неблокирующий admission. Нет
wall-clock sleep или автоматического повторения отклонённых операций.
