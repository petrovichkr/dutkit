# Внутреннее mock reconciliation

Продолжение B1 по принятой основе ADR 0003. Это **не полностью реализованная
операторская процедура**: Unix socket, peer credentials, список UID и UI явного
подтверждения ещё отсутствуют. Удалённого unlock нет.

Journal создаёт immutable plan с runtime scope, epoch и конкретной
блокировкой group/revision/job/reason. Применение сравнивает plan, confirmation
и mock evidence, затем в одной SQLite-транзакции проверяет отсутствие queued/
running jobs всей группы, удаляет только совпавшую ревизию и пишет audit.
Сбой audit откатывает удаление. Stale/replayed/cross-database plans не действуют.
История `outcome_unknown` не переписывается в success.

В core добавлены проверки здоровья и часов. `MockControl` отдельно от клиентских
интерфейсов предоставляет prepare/confirm для доверенной локальной оркестрации.
Confirm принимает exact plan и доверенный JournalContext, а не remote safe-stop
boolean. В одном сериализованном turn worker проверяет все члены группы: наличие
явного fixture, ready observation, отсутствие injected fault и подтверждение
quiescence mock-адаптера. Между проверкой и commit нет await/другого dispatch.
Внешний caller не подаёт adapter evidence.

Mock не имеет фонового I/O. `confirm_stopped` ничего не отправляет устройству
и не увеличивает read attempts; любые injected faults или identity mismatch
отклоняются. Это не метод остановки физического UART и не доказательство safe
stop реального оборудования. Снятие fault доверенным тестовым control само по
себе не снимает durable block — всё равно нужны plan и explicit confirmation.

Низкоуровневые evidence/confirmation constructors — доверенные Rust assertions,
как существующий Completion, а не authentication. Будущий socket обязан сначала
проверить локального peer и получить подтверждение показанного плана. Не
передавать MockControl, SafetyJournal или эти assertions в HTTP/MCP handlers.

Схема 2 не изменена, миграций нет. Audit `recovered` сохраняет principal,
approval request_id, group и anchor job; startup recovery отличается отсутствием
principal/request_id. Отдельная применённая revision в audit пока не хранится
(возвращается в результате). Полноценный operator-срез должен решить audit
revision storage вместе с форматом локального подтверждения, не выдавая это
промежуточное состояние за завершённую процедуру ADR 0003.

Тесты покрывают failed/uncertain stop, отсутствующий fixture, другой интерфейс
платы, stale/replay/restart, независимую группу, активные jobs, audit rollback,
poisoned core и сохранение unknown history. В реальный `/dev` обращения нет.
