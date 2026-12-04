# Именованный стенд через OpenCode

На Linux x86_64 в роли compute проверен **OpenCode 2.4.3** с продуктовым
`dutkitd` и [mock-конфигурацией TOML v2](../tests/stand_demo/lab.toml).
OpenCode использует свой MCP Streamable HTTP client; gateway находится в том же
изолированном loopback namespace. Локальный детерминированный LLM harness
получает каталог и выбирает вызовы, а OpenCode отправляет их в gateway.

## Повторить

Нужны уже собранный `dutkitd`, OpenCode в `/usr/bin`, Python 3.11+ и `bwrap`
с доступными Linux namespaces. Из корня репозитория:

```sh
# Выберите каталог на диске (здесь $HOME), с правом записи.
scratch=$(mktemp -d "$HOME/.dutkit-stand-run.XXXXXX")
python3 -B tests/clients/run.py --dutkitd target/release/dutkitd \
  --client opencode --named-stand --scratch-dir "$scratch"
python3 -B -m unittest discover -s tests/clients -p 'test_*.py'
```

Runner печатает путь к приватным артефактам и JSON-отчёт. Бинарник монтируется
read-only, без копирования. OpenCode запущен через `run --standalone` в пустом
проекте с приватным HOME/XDG. Сеть ограничена loopback; ключ модели синтетический,
два разных bearer выпущены для этого запуска. После просмотра отчёта удалите
только созданный для прогона каталог: `rm -r -- "$scratch"`.

## Наблюдавшийся результат

| Principal | Tool в каталоге модели и native `tool_use` | Результат gateway |
|---|---|---|
| Alice | `dutkit_lab_list_stands` | `uart-stand`, `available` |
| Alice, тот же сеанс | `dutkit_lab_stand_acquire` с `stand_id` из discovery | `stand-lease-1-1`, `active` |
| Bob | `dutkit_lab_stand_acquire` с тем же `stand_id` | `BUSY`, native `state.status: error` |
| Alice | `dutkit_lab_stand_release` со своей lease | `stand-lease-1-1`, `released` |
| Bob | `dutkit_lab_stand_acquire`, затем `dutkit_lab_stand_release` | новая `stand-lease-1-2`, `active` → `released` |

Все шесть результатов, включая `BUSY`, совпали в `invocation.stdout`
(native `tool_use`) и `fixture.json` (tool result в inference-запросе), включая
gateway `request_id`. `report.json` сводит это доказательство. Идентификаторы
`stand-lease-1-1` и `stand-lease-1-2` — из проверочного прогона.
SHA-256 `dutkitd` в нём: `85c8836dd95f2f221f9315df0cec10dd7aa4cb77d323539f9310bc75ab3bd203`.

Проверка охватывает native OpenCode, discovery и передачу аренды между двумя
mock principals. Качество модели, Codex для именованного стенда, TTL,
UART-сессия, физическое оборудование и отдельная топология compute–gateway
сюда не входят. Приёмка UART-сессии описана в [отдельной демонстрации](../tests/stand_demo/README.md).
