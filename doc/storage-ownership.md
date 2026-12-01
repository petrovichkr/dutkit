# Linux startup ownership перед SQLite

Повторный gate обнаружил гонку прежнего journal: два одновременных startup могли
оба получить SQLite BUSY при переходе от shared header locks к EXCLUSIVE. Это
fail-closed отказ, но нарушало проверку «ровно один победитель».

На Linux до открытия SQLite удерживается nonblocking advisory `flock` отдельного
пустого файла `<database-path>.dutkit-lock`. Новый файл создаётся 0600; существующий
не перезаписывается и не chmod-ится. Symlink, hard-linked или непустой lock-файл
отклоняется, как и symlink/hard-linked путь самой БД. Предполагается защищённый
runtime-каталог без конкурентной подмены файлов — будущий daemon обязан это
проверять. Это не sandbox для недоверенного каталога и не распределённый/NFS lock.

SQLite EXCLUSIVE остаётся вторым независимым уровнем. Guard живёт дольше SQLite
connection, закрывается после неё и **не удаляет** sidecar при освобождении:
unlink допускает два разных lock inode. Sidecar остаётся собственным runtime
артефактом, не credential. Схема БД не меняется, recovery не повторяется при BUSY.

Важно: flock нельзя ставить на дополнительно открытый DB fd. На Linux закрытие
любого такого fd может снять process-scoped POSIX locks SQLite. Этот вариант
был отвергнут после RED subprocess-теста: другой процесс смог прочитать БД при
живом journal. Отдельный sidecar сохраняет SQLite isolation и не требует своего
unsafe-кода; pinned `rustix 1.1.6` становится Linux dependency core.

Проверки: fresh/existing startup по 16 пар конкурентных клиентов, external
advisory owner, отказ без изменения epoch, отдельный процесс проверяет SQLite BUSY
после rejected competitor; permissions, persistence и сохранение foreign files.
Существующий process-exit/restart тест также проверяет освобождение ownership
при завершении процесса без destructors. Это не power-loss, target-filesystem,
NFS или аппаратная приёмка. Не-Linux платформы этим guard не поддержаны/проверены.
