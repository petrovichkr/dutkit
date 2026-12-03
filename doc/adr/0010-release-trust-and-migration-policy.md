# ADR 0010: доверие релизам и rollback runtime schema

Статус: **частично принято владельцем 2026-12-02**: offline Ed25519 bundle,
явно закреплённый администратором public key и только verification/review-only
upgrade plan. Первый срез принимает только runtime schema 3, без автоматической
миграции и restore старой БД. Отдельный узкий профиль применения и отката
пары mock-релизов согласован в [ADR 0013](0013-private-mock-release-switch.md).
Общий host installer, production trust root, rotation/retention и дальнейшая
migration policy остаются **предложениями**.

## Контекст

Roadmap E2 требует доверенного обновления исполняемого продукта и отката.
Существующий `managed upgrade` меняет только private configuration files;
SHA-256 manifest не удостоверяет подлинность релиза. Runtime schema 3 сохраняет
exchange idempotency keys, unknown jobs и recovery blocks. Schema 2 отклоняется
без автоматической миграции. Публикация public GitHub repository и успешный CI
не выбирают источник доверия релизов и не разрешают утрату runtime history.

Ниже — вопросы, которые нельзя молча решить реализацией. Независимые software
срезы (mock collector, диагностика, private files, transport/VM tests) могут
продолжаться до принятия этого ADR.

## Предлагаемая основа доверия

Выбранный вариант — подписанный offline bundle с Ed25519 и явно
закреплённым администратором public key. Private signing key не хранится в Git,
runtime или клиентских профилях. Источник скачивания сам по себе не доверенный
ключ. Произвольный request не может подменить trust root, signer или URL.

Рассмотренные альтернативы (владелец выбрал пункт 1):

1. Offline signature и отдельно закреплённый public key; GitHub — доставка.
2. GitHub artifact attestations с закреплённой repository/workflow identity и
   явно выбранной online/offline verification policy.
3. Только вручную предоставленные и отдельно проверенные администратором
   binaries; автоматический product upgrade пока не реализуется.

После выбора разрешена ограниченная реализация signed bundle verifier, но не
подписание официального релиза случайным тестовым ключом или выбор production
trust root за владельца. Проверяемый manifest связывает product/version, OS/architecture,
точные два binary artifacts, размеры/digests и поддерживаемые runtime schemas.
Никаких произвольных scripts/hooks, archive traversal, symlinks или client-supplied
executable paths. Ошибка проверки — отказ до установки или запуска.

Формат первого среза описан в [release bundles](../release-bundles.md): strict TOML,
detached raw Ed25519 signature над domain-separated точными bytes manifest,
два фиксированных artifact names и явный local pin вне bundle. Это не minisign
wire format, archive extractor, downloader или механизм key rotation.

## Предлагаемые ограничения миграций

- Миграцией управляет daemon-side local administration, не HTTP/MCP и не CLI,
  открывающий runtime DB в обход daemon ownership/policy.
- Только явно поддерживаемая пара schema versions, reviewable plan, остановка
  допуска новых операций, подтверждённое завершение уже начатых операций либо
  сохранённый fail-closed recovery. Expiry не является доказательством stop.
- Backup проверяется до изменения. Ошибка не должна автоматически заменять БД,
  запускать работу заново, очищать blocks или удалять idempotency keys.
- Binary rollback не означает schema rollback. Восстановление старого backup
  после новых операций может стереть их следы и разрешить повтор side effects.
  Рекомендуется запрещать такой restore после любой новой durable operation;
  требовать совместимый binary или отдельный operator recovery workflow.
- Uninstall по умолчанию сохраняет runtime DB, credentials и пользовательские
  данные; отказ от удаления не обходится автоматической очисткой.

## Необходимые решения

1. Выбрать trust model, первоначальный trust root и процедуру его rotation.
2. Выбрать первую поддерживаемую migration pair и допустимость rollback backup
   после начала работы новой версии; определить retention backups.
3. Отдельно согласовать contract OS setup/upgrade apply и acceptance на disposable
   Debian VM. Тестовые manual fixture units не являются готовым installer.

## Проверка после принятия

Неверный signer/digest/target/schema, повреждённый или подменённый artifact,
external edits, отказ approval, interruption до/после migration, новые jobs после
upgrade, uncertain stop и попытка rollback должны проверяться до объявления E2
завершённым. Ни подписи, ни power-loss durability, ни hardware этим предложением
не проверены и не объявляются реализованными.
