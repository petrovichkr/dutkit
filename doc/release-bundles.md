# Offline signed release review

Владелец выбрал offline Ed25519 для первого программного среза E2. Реализация
ограничена проверкой локального bundle и read-only планом; **установка, запуск
artifacts, DB inspection/migration/restore, остановка операций и rollback binaries
не разрешены этим срезом**. См. частично принятый [ADR 0010](adr/0010-release-trust-and-migration-policy.md).

```sh
dutkit --output json upgrade --plan \
  --bundle-dir /private/candidate \
  --trusted-key-file /private/approved-release-key.toml
```

`--plan` обязателен. Нет `--apply`, `--yes`, URL, installation root, DB path или
migration controls. Глобальные endpoint/bearer options не используются: команда
не связывается с gateway и не читает runtime SQLite или устройства.

## Формат v1

Bundle — заранее существующий current-UID каталог **0700** с ровно четырьмя
прямыми файлами, без symlinks, hardlinks, подкаталогов или лишних entries:

| Файл | Граница |
|---|---|
| `manifest.toml` | current UID, 0600, не более 16 KiB |
| `manifest.ed25519` | current UID, 0600, ровно 64 raw signature bytes |
| `dutkit` | current UID, 0600 или 0700, не более 128 MiB |
| `dutkitd` | current UID, 0600 или 0700, не более 128 MiB |

Binaries читаются и хешируются, **никогда не исполняются**. Проверка ELF64
little-endian header/architecture не доказывает executable health. Поддерживаются
`x86_64`/`aarch64`, профиль `debian13`, только declared runtime schema **3**.
CLI проверяет bundle для своей compile architecture; текущий дистрибутив и
фактическая установленная DB schema не проверяются и не объявляются совместимыми.

Strict TOML manifest с `deny_unknown_fields`, например:

```toml
schema_version = 1
product = "dutkit"
version = "0.1.1"
target_os = "debian13"
target_arch = "x86_64"
runtime_schema = 3

[[artifacts]]
name = "dutkit"
size_bytes = 123456
sha256 = "REPLACE_WITH_EXACT_LOWERCASE_SHA256"

[[artifacts]]
name = "dutkitd"
size_bytes = 234567
sha256 = "REPLACE_WITH_EXACT_LOWERCASE_SHA256"
```

Это иллюстрация, не готовый подписанный manifest: placeholders невалидны.
Нужны ровно две уникальные записи с фиксированными names, точным размером и
64 lowercase hex SHA-256. Версия v1 — три canonical unsigned decimal компонента
без leading zero (кроме `0`), каждый не больше u32; prerelease/build suffix пока
не поддерживается. Paths, hooks, scripts и дополнительные manifest fields запрещены.

## Подпись и pin

Подписывается **точная** последовательность:

```text
ASCII "DutKit release manifest v1" + byte 0x00 + exact manifest.toml bytes
```

Никакой повторной TOML-сериализации или неявной newline-нормализации. Формат
signature — raw Ed25519, **не minisign/OpenSSH signature format**. Strict verification
отклоняет invalid signatures и weak keys. Применяется pinned `ed25519-dalek 2.2.0`
без legacy/hazmat compatibility. Его MSRV 1.81 совместим с pinned workspace 1.88;
используется документированный `verify_strict`, а не собственная криптография.

Pin — отдельный current-UID **0600** TOML-файл вне bundle, не больше 4096 bytes:

```toml
schema_version = 1
public_key_ed25519 = "REPLACE_WITH_APPROVED_64_LOWERCASE_HEX_PUBLIC_KEY"
```

Public key — 32 bytes в lowercase hex, не private signing key. Нет встроенного
default key, TOFU, загрузки ключа из bundle или автоматического rotation. Нельзя
считать key доверенным лишь потому, что его доставили вместе с bundle: администратор
должен закрепить fingerprint через независимый доверенный канал. Signature verification
доказывает соответствие **этому явному pin**, а не сама по себе vendor identity.
Тестовые ephemeral keys не являются production trust root или официальным релизом.

## Что означает план

Успешный review содержит fingerprints/digests, version/target, размеры двух
artifacts и `plan_digest`. `signature_verified`/`release_authenticity_verified`
относятся к явному локальному public-key pin. `application_available`,
`runtime_database_inspected`, `migration_supported`, `installed_state_checked`,
`active_operations_checked`, `os_compatibility_verified` и `rollback_available`
остаются **false**. Это наблюдение bounded inputs, не capability для установки.
Будущий apply должен заново проверить inputs, runtime и активные операции.

FD-anchored reads и metadata checks отклоняют небезопасные inputs и обнаруженную
подмену во время проверки. Они не запрещают последующие edits того же UID после
завершения review. Ошибки generic JSON/exit 2, без raw manifest, signature, key,
artifact bytes или содержимого parser errors. Команда не исправляет modes и не
создаёт bundle, ключи, backups или installation files.

Четыре CLI integration tests прошли, включая локальный read-only путь и
независимость от gateway credentials. Независимый OpenSSL signer и actual CLI
прошли повторную положительную проверку и 29 отрицательных сценариев с
временным тестовым ключом. Версии, хеши и границы проверки:
[release acceptance](release-acceptance.md).
Повторная проверка после интеграции transport logs: **31 проверка PASS**,
`/tmp/opencode/dutkit-releases-4d87s727/report.json`. CI повторяет проверку с
собранными binaries и временным тестовым ключом.
