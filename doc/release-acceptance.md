# Offline-приёмка release review

Область: только проверка offline bundle и review-only upgrade plan. Это не
установка, выполнение bundle, проверка установленного состояния, проверка Debian,
миграция/rollback БД или принятие полного E2. Подпись тестового кандидата не
означает официальный релиз DutKit или доверие к production key владельца.

## Запуск

Чистые guards не запускают OpenSSL, продуктовые binaries, Docker или сеть:

```sh
python3 -B -m unittest discover -s tests/releases -p 'test_*.py'
```

Actual acceptance принимает только явно переданные, уже собранные binaries:

```sh
python3 -B tests/releases/run.py --dutkit target/release/dutkit --dutkitd target/release/dutkitd
```

Входные binaries должны иметь `nlink=1`. Cargo может создавать hardlink между
`target/release` и `deps`: в таком случае передайте явно подготовленные независимые
копии с проверенными hashes. Runner не ослабляет source guard для build outputs.

Runner ничего не компилирует, не устанавливает и не запускает службы/daemon.
Вызовы процессов ограничены фиксированным allowlist, очищенным environment,
15 секундами на команду, общим deadline 120 секунд и bounded stdout/stderr.
Никакие произвольные команды, URL hooks или архивы не принимаются.

## Независимый signing fixture

В новом private `0700` каталоге `dutkit-releases-*` под `/tmp/opencode` (либо
portable temporary root при его отсутствии) фиксируются копии входных binaries.
До копирования проверяются regular file, отсутствие symlink/hardlink и размер
не более 128 MiB; открытие использует `O_NOFOLLOW`, сравниваются inode и metadata.
Bundle binaries имеют `0600` и никогда не выполняются. Исполняется только
отдельная frozen CLI-копия для version и локального review.

Runner использует существующий root-owned `/usr/bin/openssl`, не устанавливая
пакеты. Эфемерный **TEST ONLY** Ed25519 private key и public trust file находятся
вне bundle. Public SPKI DER проверяется как точный 44-byte Ed25519 encoding.
OpenSSL подписывает `DutKit release manifest v1\0` плюс точные manifest bytes;
отдельная команда OpenSSL независимо проверяет подпись до вызова продукта.
Ключи и raw signature не выводятся в журнал и не включаются в Git.

## Наблюдаемые критерии

- Actual CLI принимает корректный TEST KEY signed candidate, возвращает реальные
  hashes/key fingerprint, две artifacts и стабильный `plan_digest` при повторе.
- Signature/authenticity verified относятся только к явному локальному public
  key. Все operational readiness flags остаются false.
- Глобальный endpoint намеренно равен `http://127.0.0.1:1`; успешный offline review
  не требует доступного gateway. Runner сам не открывает сетевых соединений.
- Wrong key/signature, tampered manifest/artifact, validly signed неправильные
  OS/arch/runtime schema, unknown/script fields, path/duplicate/extra artifacts,
  nested extra, небезопасный key mode и symlink/hardlink отклоняются.
- Core verification errors возвращают exit 2 и JSON `INVALID_ARGUMENT`.
  `--apply`, `--yes`, `--url`, `--db` отклоняются parser до вызова core:
  exit 2, пустой stdout и diagnostics в stderr. Обе ветки проверяются без
  изменения fixture inputs и создания DB.
- Сравниваются содержимое, размеры, modes и link count всего private fixture
  до/после каждого review; negative diagnostics не содержат key или local paths.

`report.json` сохраняется с `0600`: hashes, versions, фиксированные команды,
список реально выполненных проверок, PASS/FAIL. Каталог остаётся private для
разбора; runner не выполняет recursive cleanup. Не публикуйте его целиком:
private signing material намеренно остаётся только локально.

## Текущее доказательство

18 offline guards PASS. Первичный независимый OpenSSL generate/export/sign/verify
fixture PASS: `/tmp/opencode/dutkit-releases-openssl-cg9qkhh9/report.json`.

Actual CLI acceptance **PASS**:
`/tmp/opencode/dutkit-releases-uc4910fd/report.json` — 31 проверки, включая
independent OpenSSL sign/verify, repeated positive review и **29 negative cases**.
68 фиксированных subprocess commands завершились синхронно и были reaped;
daemon/службы не запускались. Private evidence и ephemeral key намеренно сохранены.
OpenSSL: `4.1.0 23 Oct 2026`; CLI: `dutkit 0.1.0`; signed test candidate: `0.1.1`,
Debian 13/x86_64, runtime schema 3. Проверенные входы:

- `dutkit`: SHA-256 `8a8b095818e13c5b1297f5e42292a16d2d48ffbcb261d2292deddfba2aeed570`.
- `dutkitd`: SHA-256 `7f16cf740db0688528d1b5abe32501bbad1869a41bd9b9cea8b3cc0ce651f69b`.

Команда использовала явные single-link copies из
`/tmp/opencode/dutkit-release-inputs-759pkk8g/`. Предыдущая попытка с Cargo outputs
отклонена до subprocess execution (`nlink=2`), report
`/tmp/opencode/dutkit-releases-i9a4t0oo/report.json`; это input-fixture failure,
не ошибка продукта. Никакой production trust root не принят этим тестом.
