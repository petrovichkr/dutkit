use dutkit_core::{
    config::Config,
    resources::DeviceCatalog,
    storage::{
        AuditAction, BlockReason, Completion, JobState, JournalContext, JournalError, SafetyJournal,
    },
};
use dutkit_protocol::{ErrorCode, Id};
use std::sync::{Arc, Barrier, Mutex};
use tempfile::TempDir;

fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    )
}

fn context(owner: &str) -> JournalContext {
    JournalContext::new(
        Id::try_from(owner.to_owned()).unwrap(),
        Id::try_from(format!("req-{owner}")).unwrap(),
    )
}

fn database() -> (TempDir, std::path::PathBuf) {
    // Keep disposable databases in the project's ignored build directory.
    let dir = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
    let path = dir.path().join("runtime.sqlite");
    (dir, path)
}

#[test]
fn one_runtime_owns_the_database_and_only_a_closed_runtime_can_restart() {
    let (_dir, path) = database();
    let first = SafetyJournal::open(&path, catalog()).unwrap();
    let epoch = first.epoch();
    let second_open = SafetyJournal::open(&path, catalog());
    assert!(
        matches!(second_open, Err(JournalError::AlreadyOwned)),
        "{second_open:?}"
    );
    drop(first);
    let second = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(second.epoch(), epoch + 1);
}

#[test]
fn concurrent_runtime_start_has_exactly_one_winner() {
    for existing in [false, true] {
        for _ in 0..16 {
            concurrent_runtime_start(existing);
        }
    }
}

fn concurrent_runtime_start(existing: bool) {
    let (_dir, path) = database();
    if existing {
        drop(SafetyJournal::open(&path, catalog()).unwrap());
    }
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let barrier = barrier.clone();
                let path = &path;
                scope.spawn(move || {
                    barrier.wait();
                    let result = SafetyJournal::open(path, catalog());
                    barrier.wait(); // The winning connection remains alive until both have tried.
                    match result {
                        Ok(_) => true,
                        Err(JournalError::AlreadyOwned) => false,
                        Err(error) => panic!("unexpected startup error: {error}"),
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.into_iter().filter(|won| *won).count(), 1);
}

#[test]
#[cfg(target_os = "linux")]
fn rejected_competitor_does_not_release_live_sqlite_posix_locks() {
    const CHILD: &str = "DUTKIT_TEST_OWNERSHIP_SQLITE_LOCK";
    if let Some(path) = std::env::var_os(CHILD) {
        let external = rusqlite::Connection::open(path).unwrap();
        external.busy_timeout(std::time::Duration::ZERO).unwrap();
        let read = external.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0));
        assert!(
            matches!(read, Err(rusqlite::Error::SqliteFailure(ref error, _)) if error.code == rusqlite::ErrorCode::DatabaseBusy),
            "{read:?}"
        );
        return;
    }
    let (_dir, path) = database();
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::AlreadyOwned)
    ));
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "rejected_competitor_does_not_release_live_sqlite_posix_locks",
        ])
        .env(CHILD, &path)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    drop(journal);
}

#[test]
#[cfg(target_os = "linux")]
fn ownership_sidecar_is_private_persistent_and_preserves_foreign_files() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, path) = database();
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    let lock = path.with_file_name("runtime.sqlite.dutkit-lock");
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(journal);
    assert!(
        lock.exists(),
        "never unlink a reusable ownership inode on release"
    );
    let foreign = dir.path().join("foreign.txt");
    std::fs::write(&foreign, b"foreign data").unwrap();
    std::fs::remove_file(&lock).unwrap();
    std::os::unix::fs::symlink(&foreign, &lock).unwrap();
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::Unavailable)
    ));
    assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign data");
    std::fs::remove_file(&lock).unwrap();
    std::fs::write(&lock, b"foreign lock file").unwrap();
    std::fs::set_permissions(&lock, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::Unavailable)
    ));
    assert_eq!(std::fs::read(&lock).unwrap(), b"foreign lock file");
    assert_eq!(
        std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[test]
#[cfg(target_os = "linux")]
fn advisory_ownership_precedes_sqlite_and_rejects_database_aliases() {
    use rustix::fs::{FlockOperation, flock};
    let (dir, path) = database();
    let epoch = SafetyJournal::open(&path, catalog()).unwrap().epoch();
    let lock_path = path.with_file_name("runtime.sqlite.dutkit-lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&lock_path)
        .unwrap();
    flock(&file, FlockOperation::NonBlockingLockExclusive).unwrap();
    // SQLite itself has no live runtime owner here. Refusal therefore proves
    // the pre-SQLite advisory guard rather than SQLite's existing lock.
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::AlreadyOwned)
    ));
    let alias = dir.path().join("alias.sqlite");
    std::fs::hard_link(&path, &alias).unwrap();
    assert!(matches!(
        SafetyJournal::open(&alias, catalog()),
        Err(JournalError::Unavailable)
    ));
    std::fs::remove_file(alias).unwrap();
    let sql = rusqlite::Connection::open(&path).unwrap();
    let stored: u64 = sql
        .query_row(
            "SELECT epoch FROM metadata WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, epoch, "rejected startup must not run recovery");
    drop(sql);
    drop(file);
    assert_eq!(
        SafetyJournal::open(&path, catalog()).unwrap().epoch(),
        epoch + 1
    );
}

#[test]
fn group_reservation_serializes_clients_but_independent_groups_remain_available() {
    let (_dir, path) = database();
    let journal = Arc::new(Mutex::new(SafetyJournal::open(&path, catalog()).unwrap()));
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = ["bench-uart-01", "bench-probe-01"]
            .into_iter()
            .map(|device| {
                let journal = journal.clone();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    journal
                        .lock()
                        .unwrap()
                        .record_queued(&context(device), device)
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(JournalError::Domain(ErrorCode::Busy))))
            .count(),
        1
    );
    assert!(
        journal
            .lock()
            .unwrap()
            .record_queued(&context("alice"), "bench-usb-01")
            .is_ok()
    );
}

#[test]
fn job_ids_do_not_authorize_another_principal() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = journal
        .record_queued(&context("alice"), "bench-uart-01")
        .unwrap();
    assert_eq!(
        journal.job(&context("bob"), job.id.as_str()),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        journal.record_started(&context("bob"), job.id.as_str()),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        journal.cancel_queued(&context("bob"), job.id.as_str()),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        journal.record_finished(&context("bob"), job.id.as_str(), Completion::SafeSuccess),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        journal
            .job(&context("alice"), job.id.as_str())
            .unwrap()
            .state,
        JobState::Queued
    );
    assert_eq!(
        journal.record_queued(&context("alice"), "unknown"),
        Err(JournalError::Domain(ErrorCode::NotFound))
    );
    assert_eq!(
        journal.job(&context("alice"), "' OR 1=1 --"),
        Err(JournalError::Domain(ErrorCode::NotFound))
    );
}

#[test]
fn start_is_not_replayed_and_only_confirmed_completion_frees_a_group() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let ctx = context("alice");
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    assert_eq!(
        journal.record_finished(&ctx, job.id.as_str(), Completion::SafeSuccess),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    assert_eq!(
        journal.record_started(&ctx, job.id.as_str()),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    assert_eq!(
        journal.cancel_queued(&ctx, job.id.as_str()),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    assert_eq!(
        journal.record_queued(&ctx, "bench-probe-01"),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    journal
        .record_finished(&ctx, job.id.as_str(), Completion::SafeSuccess)
        .unwrap();
    assert_eq!(
        journal.job(&ctx, job.id.as_str()).unwrap().state,
        JobState::Succeeded
    );
    assert!(journal.record_queued(&ctx, "bench-probe-01").is_ok());
}

#[test]
fn uncertainty_and_failed_cleanup_remain_blocked_across_restarts() {
    for (completion, reason) in [
        (Completion::Uncertain, BlockReason::UncertainResult),
        (Completion::CleanupFailed, BlockReason::CleanupFailed),
    ] {
        let (_dir, path) = database();
        let ctx = context("alice");
        let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
        let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
        journal.record_started(&ctx, job.id.as_str()).unwrap();
        journal
            .record_finished(&ctx, job.id.as_str(), completion)
            .unwrap();
        let block = journal.blocked_group("bench-board-01").unwrap().unwrap();
        assert_eq!(block.reason, reason);
        assert_eq!(
            journal.record_finished(&ctx, job.id.as_str(), Completion::SafeSuccess),
            Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
        );
        drop(journal);
        let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
        assert_eq!(
            journal.blocked_group("bench-board-01").unwrap(),
            Some(block)
        );
        assert_eq!(
            journal.record_queued(&ctx, "bench-probe-01"),
            Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
        );
        assert!(journal.record_queued(&ctx, "bench-usb-01").is_ok());
    }
}

#[test]
fn unfinished_jobs_are_recovered_atomically_and_never_automatically_restarted() {
    let (_dir, path) = database();
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let running = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, running.id.as_str()).unwrap();
    let queued = journal.record_queued(&ctx, "bench-usb-01").unwrap();
    drop(journal);
    for _ in 0..2 {
        let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
        for job in [&running, &queued] {
            assert_eq!(
                journal.job(&ctx, job.id.as_str()).unwrap().state,
                JobState::OutcomeUnknown
            );
            assert_eq!(
                journal.record_started(&ctx, job.id.as_str()),
                Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
            );
            assert_eq!(
                journal
                    .blocked_group(job.group_id.as_str())
                    .unwrap()
                    .unwrap()
                    .reason,
                BlockReason::RestartedOperation
            );
        }
        assert_eq!(
            journal
                .audit_events()
                .unwrap()
                .iter()
                .filter(|event| event.action == AuditAction::Recovered)
                .count(),
            2
        );
    }
}

#[test]
fn safe_failure_and_queued_cancellation_leave_no_recovery_block() {
    let (_dir, path) = database();
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let canceled = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.cancel_queued(&ctx, canceled.id.as_str()).unwrap();
    journal.cancel_queued(&ctx, canceled.id.as_str()).unwrap();
    let failed = journal.record_queued(&ctx, "bench-probe-01").unwrap();
    journal.record_started(&ctx, failed.id.as_str()).unwrap();
    journal
        .record_finished(&ctx, failed.id.as_str(), Completion::SafeFailure)
        .unwrap();
    drop(journal);
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.job(&ctx, canceled.id.as_str()).unwrap().state,
        JobState::Canceled
    );
    assert_eq!(
        journal.job(&ctx, failed.id.as_str()).unwrap().state,
        JobState::Failed
    );
    assert_eq!(journal.blocked_group("bench-board-01").unwrap(), None);
}

#[test]
fn audit_records_only_typed_metadata_and_never_selector_or_payload() {
    let (_dir, path) = database();
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    journal
        .record_finished(&ctx, job.id.as_str(), Completion::SafeSuccess)
        .unwrap();
    let events = journal.audit_events().unwrap();
    assert_eq!(
        events.iter().map(|event| event.action).collect::<Vec<_>>(),
        [
            AuditAction::Queued,
            AuditAction::Started,
            AuditAction::Finished
        ]
    );
    for event in &events {
        assert_eq!(event.principal_id.as_ref().unwrap().as_str(), "alice");
        assert_eq!(event.request_id.as_ref().unwrap().as_str(), "req-alice");
        assert_eq!(event.job_id, job.id);
        assert!(event.timestamp_unix_ms > 0);
        assert_eq!(event.epoch, journal.epoch());
    }
    let text = format!("{events:?}");
    assert!(!text.contains("/dev/"));
    assert!(!text.contains("REPLACE_WITH_APPROVED"));
}

#[test]
fn foreign_database_and_future_schema_are_not_modified() {
    let (_dir, path) = database();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE foreign_data (value TEXT); INSERT INTO foreign_data VALUES ('preserve');",
        )
        .unwrap();
    drop(connection);
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::IncompatibleDatabase)
    ));
    let connection = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT value FROM foreign_data", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "preserve"
    );
    assert_eq!(
        connection
            .query_row("PRAGMA application_id", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    drop(connection);

    let (_dir2, path2) = database();
    drop(SafetyJournal::open(&path2, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path2).unwrap();
    connection.pragma_update(None, "user_version", 999).unwrap();
    drop(connection);
    assert!(matches!(
        SafetyJournal::open(&path2, catalog()),
        Err(JournalError::IncompatibleDatabase)
    ));
    let connection = rusqlite::Connection::open(&path2).unwrap();
    assert_eq!(
        connection
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        999
    );
}

#[test]
fn topology_changes_cannot_rename_a_blocked_resource_to_escape_recovery() {
    let (_dir, path) = database();
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let ctx = context("alice");
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    drop(journal);
    let toml =
        include_str!("../../../config/lab.example.toml").replace("bench-board-01", "renamed-board");
    let changed = DeviceCatalog::from_config(&Config::parse(&toml).unwrap());
    assert!(matches!(
        SafetyJournal::open(&path, changed),
        Err(JournalError::RegistryChanged)
    ));
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.job(&ctx, job.id.as_str()).unwrap().state,
        JobState::OutcomeUnknown
    );
}

#[test]
fn failed_audit_write_rolls_back_job_and_group_reservation() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT, 'MOCK_PRIVATE_STORAGE_ERROR'); END;").unwrap();
    drop(connection);
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let error = journal
        .record_queued(&context("alice"), "bench-uart-01")
        .unwrap_err();
    assert_eq!(error, JournalError::Unavailable);
    assert!(!format!("{error:?} {error}").contains("MOCK_PRIVATE_STORAGE_ERROR"));
    assert!(journal.audit_events().unwrap().is_empty());
    drop(journal);
    let connection = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM jobs", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        0
    );
    connection
        .execute_batch("DROP TRIGGER reject_audit;")
        .unwrap();
    drop(connection);
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert!(
        journal
            .record_queued(&context("alice"), "bench-probe-01")
            .is_ok()
    );
}

#[test]
fn failed_recovery_transaction_preserves_old_epoch_job_and_lock_evidence() {
    let (_dir, path) = database();
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let epoch = journal.epoch();
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    drop(journal);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_recovery BEFORE INSERT ON audit WHEN NEW.action = 'recovered' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::Unavailable)
    ));
    let connection = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT epoch FROM metadata", [], |row| row.get::<_, u64>(0))
            .unwrap(),
        epoch
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT state FROM jobs WHERE id = ?1",
                [job.id.as_str()],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
        "running"
    );
    connection
        .execute_batch("DROP TRIGGER reject_recovery;")
        .unwrap();
    drop(connection);
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.job(&ctx, job.id.as_str()).unwrap().state,
        JobState::OutcomeUnknown
    );
    assert!(journal.blocked_group("bench-board-01").unwrap().is_some());
}

#[test]
fn sqlite_prefixed_foreign_table_is_not_mistaken_for_an_internal_table() {
    let (_dir, path) = database();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TABLE sqliteforeign (value TEXT); INSERT INTO sqliteforeign VALUES ('preserve');").unwrap();
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::IncompatibleDatabase)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn sequence_exhaustion_never_reuses_ids_or_wraps_the_epoch() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("UPDATE metadata SET next_job = ?1", [i64::MAX])
        .unwrap();
    drop(connection);
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.record_queued(&context("alice"), "bench-uart-01"),
        Err(JournalError::SequenceExhausted)
    );
    assert!(journal.audit_events().unwrap().is_empty());
    drop(journal);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .execute("UPDATE metadata SET epoch = ?1", [i64::MAX])
        .unwrap();
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::SequenceExhausted)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn failed_completion_commit_cannot_free_a_running_group() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_finish BEFORE INSERT ON audit WHEN NEW.action = 'finished' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    assert_eq!(
        journal.record_finished(&ctx, job.id.as_str(), Completion::SafeSuccess),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        journal.job(&ctx, job.id.as_str()).unwrap().state,
        JobState::Running
    );
    assert_eq!(
        journal.record_queued(&ctx, "bench-probe-01"),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    drop(journal);
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.job(&ctx, job.id.as_str()).unwrap().state,
        JobState::OutcomeUnknown
    );
}

#[test]
fn failed_start_commit_leaves_job_queued_and_cannot_authorize_dispatch() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_start BEFORE INSERT ON audit WHEN NEW.action = 'started' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    assert_eq!(
        journal.record_started(&ctx, job.id.as_str()),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        journal.job(&ctx, job.id.as_str()).unwrap().state,
        JobState::Queued
    );
    assert_eq!(
        journal.record_queued(&ctx, "bench-probe-01"),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
}

#[test]
fn process_exit_without_destructors_preserves_uncertain_operation() {
    const CHILD_PATH: &str = "DUTKIT_JOURNAL_CRASH_TEST_PATH";
    if let Some(path) = std::env::var_os(CHILD_PATH) {
        let mut journal = SafetyJournal::open(std::path::Path::new(&path), catalog()).unwrap();
        let ctx = context("alice");
        let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
        journal.record_started(&ctx, job.id.as_str()).unwrap();
        // Simulate process loss after durable start and before saving a result.
        // exit deliberately skips Rust destructors; there is no hardware side effect.
        std::process::exit(86);
    }
    let (_dir, path) = database();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "process_exit_without_destructors_preserves_uncertain_operation",
        ])
        .env(CHILD_PATH, &path)
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(86),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let block = journal.blocked_group("bench-board-01").unwrap().unwrap();
    assert_eq!(block.reason, BlockReason::RestartedOperation);
    assert_eq!(
        journal
            .job(&context("alice"), block.job_id.as_str())
            .unwrap()
            .state,
        JobState::OutcomeUnknown
    );
    assert_eq!(
        journal.record_queued(&context("alice"), "bench-uart-01"),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
}

#[test]
fn startup_rejects_broken_foreign_keys_without_changing_the_database() {
    let (_dir, path) = database();
    let ctx = context("alice");
    let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.cancel_queued(&ctx, job.id.as_str()).unwrap();
    drop(journal);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    connection
        .execute("UPDATE jobs SET group_id = 'missing-group'", [])
        .unwrap();
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        SafetyJournal::open(&path, catalog()),
        Err(JournalError::Unavailable)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn journal_requires_a_file_backed_database() {
    for path in [std::path::Path::new(""), std::path::Path::new(":memory:")] {
        assert!(matches!(
            SafetyJournal::open(path, catalog()),
            Err(JournalError::Unavailable)
        ));
    }
}

#[test]
#[cfg(unix)]
fn new_database_is_owner_only_and_existing_foreign_permissions_are_preserved() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, path) = database();
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    drop(journal);
    let (_other_dir, other_path) = database();
    let connection = rusqlite::Connection::open(&other_path).unwrap();
    connection
        .execute_batch("CREATE TABLE foreign_data (value TEXT);")
        .unwrap();
    drop(connection);
    std::fs::set_permissions(&other_path, std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        SafetyJournal::open(&other_path, catalog()),
        Err(JournalError::IncompatibleDatabase)
    ));
    assert_eq!(
        std::fs::metadata(&other_path).unwrap().permissions().mode() & 0o777,
        0o640
    );
}
