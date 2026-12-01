# Внутренняя инвентаризация worker

Продолжение B1: `MockClient::list_devices/get_device` используют сериализованный
`GatewayCore`, тот же каталог, наблюдения, leases и safety journal. Это ещё не
HTTP/MCP DTO и не работающий сервер.

Проекция содержит logical ID, группу, тип, разрешённые конфигурацией capabilities
и независимые признаки availability/leased/executing/reconciliation_required.
`ready` не означает разрешение операции. Неопределённость группы видна у всех
её интерфейсов и сохраняется после TTL и рестарта.

В inventory нет selectors, физических identity, payload, principal, lease/job ID.
Capabilities описывают конфигурацию устройства, а не права текущего клиента.
Policy применяется в core; все текущие роли могут читать inventory, но observer
не получает право acquire. Фильтр типа и порядок ID детерминированы.

Чтение не вызывает адаптер, не создаёт jobs, не меняет lease и не очищает
блокировки. TTL вычисляется по проверяемым монотонным часам без записи перехода
expiry только из-за просмотра inventory. Ошибка часов/storage закрывает core,
а не превращается в пустой список или `ready`.

Проверки: `cargo test -p dutkitd --test mock_worker --locked`, в том числе
`inventory_is_redacted_read_only_and_projects_group_ttl` и
`ready_inventory_never_hides_persistent_uncertainty`. Публичные authentication,
HTTP/MCP и схема summary-состояния этим срезом не определяются.
