# Взять стенд и открыть его консоль

Локальная демонстрация для Linux: один виртуальный UART, два пользователя
DutKit, один терминал инженера. Нужны Rust из `rust-toolchain.toml`, Bash,
Python 3 (только для извлечения ID из JSON) и GNU Screen. Все блоки выполняйте
в одной оболочке из корня репозитория. Физических устройств не требуется.

### Запустить шлюз

```bash
cargo build --workspace --release --locked
umask 077
LAB=$(mktemp -d)
mkdir "$LAB/runtime"
cp tests/stand_demo/lab.toml "$LAB/lab.toml"
cat > "$LAB/fixture.json" <<'JSON'
{"schema_version":1,"devices":[{"device_id":"demo-uart","identity":"demo-virtual-uart","bytes":[]}]}
JSON
D=target/release/dutkitd
"$D" credentials init --store "$LAB/credentials.json"
for who in alice bob; do
  "$D" credentials issue --store "$LAB/credentials.json" --credential-id "$who-key" \
    --principal "$who" --role tester --token-file "$LAB/$who.token"
done
PORT=18765
"$D" serve --config "$LAB/lab.toml" --credentials "$LAB/credentials.json" \
  --mock-fixtures "$LAB/fixture.json" --runtime-dir "$LAB/runtime" --listen-port "$PORT" &
GATEWAY=$!
```

Дождитесь сообщения о готовности с `backend: "mock"` в stderr. Если порт
занят, выберите свободный `PORT` и повторите только запуск `serve`.

### Проверить, кому принадлежит стенд

```bash
client() {
  local who=$1
  shift
  target/release/dutkit --endpoint "http://127.0.0.1:$PORT" \
    --token-file "$LAB/$who.token" --output json "$@"
}
take() {
  client "$1" stand lease acquire uart-stand --ttl "$2" |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["data"]["lease_id"])'
}
client alice stands list
LEASE=$(take alice 60)
client bob stand lease acquire uart-stand
```

Ожидайте `BUSY` у Bob (код завершения 4). Осталось не более 60 секунд до
окончания аренды Alice. Если не успели открыть консоль, возьмите новую аренду.

### Войти в UART и дождаться истечения аренды

```bash
client alice uart attach demo-uart --lease "$LEASE" &
ATTACH=$!
```

`attach` напечатает в stderr путь вида `/dev/pts/7`. Запустите `screen`,
**подставив напечатанный путь**:

```bash
screen /dev/pts/7 115200
```

Напечатайте несколько букв: виртуальный UART возвращает их обратно. Оставьте
Screen открытым. По истечении аренды шлюз закроет поток, и Screen вернёт вас
в оболочку без команды отключения. Теперь проверьте старую аренду и передачу:

```bash
wait "$ATTACH" || echo "attach завершился с кодом $?; проверьте состояние аренды"
client alice stand lease get "$LEASE"
client alice uart attach demo-uart --lease "$LEASE"
NEXT=$(take bob 60)
client bob stand lease get "$NEXT"
client bob stand lease release "$NEXT"
kill "$GATEWAY"
wait "$GATEWAY"
```

При неожиданном обрыве `attach` завершится с кодом 5 и сообщит, что причина
неизвестна. Подсказка в stderr укажет ID исходной аренды для `stand lease get`:
сохраните тот же endpoint и тот же источник credentials (`--token-file` или
`DUTKIT_TOKEN_FILE`). `attach` сам не проверяет аренду и не переподключается.
В этом сценарии `get` для Alice должен показать `expired`. Повторный `attach`
Alice должен вернуть `LEASE_EXPIRED`, а `get` для Bob —
новую активную аренду. В `$LAB` остаются только файлы этого прогона, включая
приватные тестовые ключи. Для автоматической проверки **обоих** вариантов
передачи (`release` и TTL) с Bob через MCP есть [готовое демо](../tests/stand_demo/README.md).
Для блокировки после аварийного рестарта см. [процедуру оператора](operator-socket.md).
