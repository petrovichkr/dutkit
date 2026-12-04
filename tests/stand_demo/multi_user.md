# Один mock-стенд, два Unix UID на Debian 13

Один сценарий явного `stand lease release` на базе [Debian-прогона](debian.md).
Оба клиента используют обычные `dutkit` и GNU Screen. Alice (`10001`) и Bob
(`10002`) имеют разные primary GID, отдельные каталоги `0700`, bearer-файлы
`0600` и сокеты Screen. Gateway работает как `10003` с отдельными
credential store и runtime. У всех трёх процессов нет capabilities и
дополнительных групп. Контейнерный root только готовит файлы, запускает
процессы под нужными UID и убирает их при сбое.

## Запуск человеком или CI

Из корня репозитория, с локальным `debian:13-slim` и готовыми release-бинарниками:

```bash
bash tests/stand_demo/multi_user.sh target/release
```

Для собственного CI build: `cargo build --workspace --release --locked` перед
запуском. Для повторения с теми же артефактами сверьте хеши ниже перед запуском;
контейнер тоже печатает SHA-256 фактически скопированных бинарников. Python и
Screen устанавливаются только при сборке временного образа из Debian apt.
Запуск — `--network=none` с loopback, без bind mounts и host devices; бинарники
и сценарий передаются через `docker cp`. Сценарий сам создаёт и удаляет свой
контейнер и тег образа.

## Как выдать bearer другому Unix UID

Штатный `dutkitd credentials issue` выполняет администратор от UID gateway:
его store и выходной файл должны лежать в каталогах `0700`, принадлежащих
этому UID. Прямая выдача в домашний каталог клиента ожидаемо отклоняется.
CLI, в свою очередь, читает только защищённый файл, принадлежащий UID клиента.

Понадобятся доверенный локальный администратор, зарегистрированные аккаунты,
абсолютные пути без symlink и отдельные каталоги `0700`, принадлежащие
соответствующим аккаунтам. Пример для каталогов контейнера; `dutkitd` должен
быть доступен по `PATH` либо задан абсолютным путём. Выполните в Bash от
администратора, которому разрешено запускать команды от имени этих UID:

```bash
set -euo pipefail
as_user() {
    local who=$1
    shift
    setpriv --reuid "$(id -u "$who")" --regid "$(id -g "$who")" \
        --clear-groups --no-new-privs -- "$@"
}
store=/work/gateway/credentials.json
as_user gateway dutkitd credentials init --store "$store"  # один раз для нового store
for who in alice bob; do
    staged=/work/gateway/$who.token
    token_file=/work/$who/token
    as_user gateway dutkitd credentials issue --store "$store" \
        --credential-id "$who-key" --principal "$who" --role tester --token-file "$staged"
    as_user gateway cat -- "$staged" |
        as_user "$who" sh -euC -c 'umask 077; cat > "$1"' sh "$token_file"
    as_user gateway rm -- "$staged"
done
```

Правая сторона pipe создаёт новый файл `0600` от UID клиента (`-C` запрещает
перезапись). Секрет передаётся по анонимному pipe, без значения в argv,
переменных окружения и в выводе. Если передача не завершилась успешно,
не повторяйте `issue` вслепую: запись в store уже могла быть опубликована.
См. [администрирование credentials](../../doc/credential-admin.md).
Для ручного подключения выполните [штатный сценарий](../../doc/stand-quickstart.md)
с `/work/<account>/token`: `dutkit uart attach` и Screen запускаются из одной
и той же Unix-учётки клиента.

## Проверки сценария

1. Оба CLI подключаются к одному mock gateway. Оба получают `EACCES` при
   `open(O_RDONLY)` чужого bearer-файла и store gateway.
2. Alice берёт стенд и получает свой UART loopback в Screen с выключенным
   локальным echo. Пока её `attach` и Screen живы, обычный `open(O_RDWR)` её
   PTY от Bob возвращает `EACCES`. Bob получает `BUSY` на acquire и
   `FORBIDDEN` на attach по ID Alice.
3. После release Alice её `attach` и Screen завершаются без сигнала сценария,
   старый дескриптор даёт `EIO` на запись и EOF на чтение, старый PTY исчезает.
   Bob получает новый ID аренды того же стенда и свой loopback в Screen. В
   прогоне ядро переиспользовало `/dev/pts/0`; `open(O_RDWR)` от Alice вернул
   `EACCES`. С действующим bearer Alice старый ID даёт `LEASE_EXPIRED`, пока
   Bob подключён. Затем Bob освобождает стенд.

## Результат 2026-12-04

**PASS**, `ExitCode=0`, `OOMKilled=false`: Debian 13.8 x86_64, glibc 2.41,
Python 3.13 (`python3 3.13.5-1`), GNU Screen `4.9.1-3`, Docker 29.9.3.
Контейнер и его тег удалены. Проверялся явный release в mock, с сохранением
действующих bearer; TTL и отзыв самих bearer не запускались.

Использованы уже имевшиеся локальные release-бинарники. Их хеши совпали на
хосте и в контейнере; они отличаются от артефактов [предыдущего прогона](debian.md).
Зафиксированы конкретные файлы, без предположения о точном source revision сборки:

```bash
sha256sum -c <<'HASHES'
73d04e16c46f1241f21a6d458f47a353da893034b018bc802b10cca067b2c2d4  target/release/dutkit
85c8836dd95f2f221f9315df0cec10dd7aa4cb77d323539f9310bc75ab3bd203  target/release/dutkitd
HASHES
```
