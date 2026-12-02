use dutkit_core::{
    clock::ManualClock,
    config::Config,
    gateway::{AccessContext, ExchangeSpec, GatewayCore},
    policy::Role,
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
    storage::{Completion, JobState, JournalError},
};
use dutkit_protocol::{AcquireRequest, ErrorCode, Id};

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}

fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    )
}

fn context(owner: &str) -> AccessContext {
    AccessContext::new(id(owner), Role::Tester, id("request"))
}

fn ready<C: dutkit_core::clock::Clock>(core: &mut GatewayCore<C>) {
    for device in ["bench-uart-01", "bench-probe-01", "bench-usb-01"] {
        core.observe(
            device,
            ObservationState::Ready {
                identity: DeviceIdentity::try_from(device.to_owned()).unwrap(),
            },
        )
        .unwrap();
    }
}

fn spec<C: dutkit_core::clock::Clock>(
    core: &mut GatewayCore<C>,
    owner: &AccessContext,
) -> ExchangeSpec {
    let lease = core
        .acquire(
            owner,
            &AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .unwrap();
    ExchangeSpec {
        device_id: id("bench-uart-01"),
        lease_id: lease.lease_id,
        test_profile_id: id("mock-ping"),
        timeout_ms: 1000,
        idempotency_key: id("key"),
    }
}

#[derive(Clone, Default)]
struct SharedClock(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl dutkit_core::clock::Clock for SharedClock {
    fn elapsed(&self) -> std::time::Duration {
        std::time::Duration::from_secs(self.0.load(std::sync::atomic::Ordering::SeqCst))
    }
}

#[test]
fn ttl_and_identity_are_checked_before_dispatch() {
    for changed_identity in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let clock = SharedClock::default();
        let alice = context("alice");
        let mut core = GatewayCore::open(&dir.path().join("db"), catalog(), clock.clone()).unwrap();
        ready(&mut core);
        let spec = spec(&mut core, &alice);
        let job = core.queue_exchange(&alice, &spec).unwrap().job;
        core.start_exchange(&alice, &job.id).unwrap();
        if changed_identity {
            core.observe(
                "bench-probe-01",
                ObservationState::Ready {
                    identity: DeviceIdentity::try_from("replacement".to_owned()).unwrap(),
                },
            )
            .unwrap();
        } else {
            clock.0.store(3600, std::sync::atomic::Ordering::SeqCst);
        }
        let mut called = false;
        assert!(
            core.dispatch_exchange(&alice, &job.id, || {
                called = true;
                Completion::SafeSuccess
            })
            .is_err()
        );
        assert!(!called);
        assert_eq!(
            core.job(&alice, &job.id).unwrap().state,
            if changed_identity {
                JobState::OutcomeUnknown
            } else {
                JobState::Failed
            }
        );
        assert_eq!(
            core.blocked_group("bench-board-01").unwrap().is_some(),
            changed_identity
        );
        let mut new_key = spec.clone();
        new_key.idempotency_key = id("new-key");
        assert!(core.queue_exchange(&alice, &new_key).is_err());
        assert_eq!(core.queue_exchange(&alice, &spec).unwrap().job.id, job.id);
    }
}

#[test]
fn test_exchange_capability_is_required_and_read_logs_is_not() {
    for (permissions, allowed) in [
        ("[\"approved_test_exchange\"]", true),
        ("[\"read_logs\"]", false),
    ] {
        let configuration = include_str!("../../../config/lab.example.toml")
            .replace("[\"read_logs\", \"approved_test_exchange\"]", permissions);
        let dir = tempfile::tempdir().unwrap();
        let alice = context("alice");
        let mut core = GatewayCore::open(
            &dir.path().join("db"),
            DeviceCatalog::from_config(&Config::parse(&configuration).unwrap()),
            ManualClock::default(),
        )
        .unwrap();
        ready(&mut core);
        let spec = spec(&mut core, &alice);
        if allowed {
            let job = core.queue_exchange(&alice, &spec).unwrap().job;
            core.start_exchange(&alice, &job.id).unwrap();
            assert_eq!(
                core.dispatch_exchange(&alice, &job.id, || Completion::SafeSuccess)
                    .unwrap()
                    .state,
                JobState::Succeeded
            );
        } else {
            assert_eq!(
                core.queue_exchange(&alice, &spec),
                Err(JournalError::Domain(ErrorCode::Forbidden))
            );
        }
    }
}

#[test]
fn keys_are_owner_scoped_group_busy_and_cancellation_does_not_replay() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let bob = context("bob");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let first_spec = spec(&mut core, &alice);
    let first = core.queue_exchange(&alice, &first_spec).unwrap().job;
    let mut other = first_spec.clone();
    other.idempotency_key = id("other-key");
    assert_eq!(
        core.queue_exchange(&alice, &other),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    assert!(core.queue_exchange(&bob, &first_spec).is_err());
    core.cancel_exchange(&alice, &first.id).unwrap();
    assert_eq!(
        core.queue_exchange(&alice, &first_spec).unwrap().job.state,
        JobState::Canceled
    );
    core.release(&alice, &first_spec.lease_id).unwrap();
    let bob_spec = spec(&mut core, &bob);
    let second = core.queue_exchange(&bob, &bob_spec).unwrap();
    assert!(second.created);
    assert_ne!(second.job.id, first.id);
    assert!(core.job(&bob, &first.id).is_err());
}

#[test]
fn uncertain_completion_and_panic_never_allow_another_callback() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let first_spec = spec(&mut core, &alice);
    let first = core.queue_exchange(&alice, &first_spec).unwrap().job;
    core.start_exchange(&alice, &first.id).unwrap();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = core.dispatch_exchange(&alice, &first.id, || panic!("adapter panic"));
    }));
    assert!(panic.is_err());
    let mut called = false;
    assert_eq!(
        core.dispatch_exchange(&alice, &first.id, || {
            called = true;
            Completion::SafeSuccess
        }),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
    assert!(!called);
    assert_eq!(
        core.job(&alice, &first.id).unwrap().state,
        JobState::Running
    );
    // Restart must retain both the key and recovery block for this dispatch.
    drop(core);
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    assert_eq!(
        core.queue_exchange(&alice, &first_spec).unwrap().job.state,
        JobState::OutcomeUnknown
    );
    assert!(core.blocked_group("bench-board-01").unwrap().is_some());

    let dir = tempfile::tempdir().unwrap();
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    assert_eq!(
        core.dispatch_exchange(&alice, &job.id, || Completion::Uncertain)
            .unwrap()
            .state,
        JobState::OutcomeUnknown
    );
    assert!(core.blocked_group("bench-board-01").unwrap().is_some());
}

#[test]
fn queue_audit_failure_rolls_back_job_mapping_and_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let mut core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    drop(core);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER reject_queue BEFORE INSERT ON audit WHEN NEW.action = 'queued' BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END;").unwrap();
    drop(db);
    core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let alice = context("alice");
    let request = spec(&mut core, &alice);
    assert!(core.queue_exchange(&alice, &request).is_err());
    assert!(core.queue_exchange(&alice, &request).is_err());
    drop(core);
    let db = rusqlite::Connection::open(&path).unwrap();
    for table in ["jobs", "lease_jobs", "exchange_requests", "audit"] {
        let count: u64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    let sequence: u64 = db
        .query_row("SELECT next_job FROM metadata", [], |row| row.get(0))
        .unwrap();
    assert_eq!(sequence, 0);
}

#[test]
fn old_schema_is_rejected_without_automatic_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA application_id = 1146374996; PRAGMA user_version = 2; CREATE TABLE foreign_evidence (value TEXT); INSERT INTO foreign_evidence VALUES ('keep');").unwrap();
    drop(db);
    assert!(matches!(
        GatewayCore::open(&path, catalog(), ManualClock::default()),
        Err(JournalError::IncompatibleDatabase)
    ));
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |row| row.get::<_, u64>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        db.query_row("SELECT value FROM foreign_evidence", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "keep"
    );
}

#[test]
fn claimed_current_schema_without_exchange_table_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    drop(GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    let epoch: u64 = db
        .query_row("SELECT epoch FROM metadata", [], |row| row.get(0))
        .unwrap();
    db.execute_batch("DROP TABLE exchange_requests").unwrap();
    drop(db);
    assert!(GatewayCore::open(&path, catalog(), ManualClock::default()).is_err());
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row("SELECT epoch FROM metadata", [], |row| row.get::<_, u64>(0))
            .unwrap(),
        epoch
    );
}

#[test]
fn request_bounds_and_exact_parameter_conflicts_do_not_create_more_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    for timeout in [0, 99, 5001, u64::MAX] {
        let mut invalid = request.clone();
        invalid.timeout_ms = timeout;
        assert_eq!(
            core.queue_exchange(&alice, &invalid),
            Err(JournalError::Domain(ErrorCode::InvalidArgument))
        );
    }
    let first = core.queue_exchange(&alice, &request).unwrap().job;
    for field in ["timeout", "profile", "lease"] {
        let mut changed = request.clone();
        match field {
            "timeout" => changed.timeout_ms += 1,
            "profile" => changed.test_profile_id = id("another-fixed-profile"),
            "lease" => changed.lease_id = id("missing-lease"),
            _ => unreachable!(),
        }
        assert_eq!(
            core.queue_exchange(&alice, &changed),
            Err(JournalError::Domain(ErrorCode::InvalidArgument))
        );
    }
    // A changed request_id is not part of the idempotency identity.
    let retry = AccessContext::new(id("alice"), Role::Tester, id("retry-request"));
    assert_eq!(
        core.queue_exchange(&retry, &request).unwrap().job.id,
        first.id
    );
}

#[test]
fn dispatch_checks_ttl_again_after_durable_marker_commit() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    };
    #[derive(Clone, Default)]
    struct JumpClock {
        now: Arc<AtomicU64>,
        jump: Arc<AtomicBool>,
    }
    impl dutkit_core::clock::Clock for JumpClock {
        fn elapsed(&self) -> std::time::Duration {
            let now = if self.jump.load(Ordering::SeqCst) {
                self.now.fetch_add(60, Ordering::SeqCst)
            } else {
                self.now.load(Ordering::SeqCst)
            };
            std::time::Duration::from_secs(now)
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let clock = JumpClock::default();
    let alice = context("alice");
    let mut core = GatewayCore::open(&dir.path().join("db"), catalog(), clock.clone()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    clock.jump.store(true, Ordering::SeqCst);
    let mut called = false;
    assert_eq!(
        core.dispatch_exchange(&alice, &job.id, || {
            called = true;
            Completion::SafeSuccess
        }),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert!(!called);
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Failed);
    let replay = core.queue_exchange(&alice, &request).unwrap();
    assert!(!replay.created);
    assert_eq!(replay.job.id, job.id);
    assert_eq!(replay.job.state, JobState::Failed);
    assert!(core.blocked_group("bench-board-01").unwrap().is_none());
    clock.jump.store(false, Ordering::SeqCst);
    core.release(&alice, &request.lease_id).unwrap();
    let successor = core
        .acquire(
            &alice,
            &AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .unwrap();
    assert_ne!(successor.lease_id, request.lease_id);
}

#[test]
fn replay_cannot_bypass_current_catalog_capability_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let alice = context("alice");
    let mut core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    core.queue_exchange(&alice, &request).unwrap();
    drop(core);
    let configuration = include_str!("../../../config/lab.example.toml").replace(
        "[\"read_logs\", \"approved_test_exchange\"]",
        "[\"read_logs\"]",
    );
    let mut core = GatewayCore::open(
        &path,
        DeviceCatalog::from_config(&Config::parse(&configuration).unwrap()),
        ManualClock::default(),
    )
    .unwrap();
    assert_eq!(
        core.queue_exchange(&alice, &request),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
}

#[test]
fn legacy_read_start_cannot_start_an_exchange_job() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    // The catalog grants both capabilities, so ReadLogs policy alone cannot
    // distinguish an exchange job from a legacy read job.
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    assert_eq!(
        core.start_read(&alice, &job.id),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Queued);
    core.start_exchange(&alice, &job.id).unwrap();
}

#[test]
fn legacy_read_dispatch_cannot_bypass_exchange_one_shot_marker() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    let mut calls = 0;
    for _ in 0..2 {
        assert_eq!(
            core.dispatch_read(&alice, &job.id, || {
                calls += 1;
                Ok(vec![])
            }),
            Err(JournalError::Domain(ErrorCode::InvalidArgument))
        );
    }
    assert_eq!(calls, 0);
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Running);
    assert_eq!(
        core.dispatch_exchange(&alice, &job.id, || {
            calls += 1;
            Completion::SafeSuccess
        })
        .unwrap()
        .state,
        JobState::Succeeded
    );
    assert_eq!(calls, 1);
}

#[test]
fn legacy_read_completion_cannot_settle_an_undispatched_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    assert_eq!(
        core.complete_read(&alice, &job.id, Completion::SafeSuccess),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Running);
    core.dispatch_exchange(&alice, &job.id, || Completion::SafeSuccess)
        .unwrap();
}

#[test]
fn replay_survives_restart_without_requiring_old_live_lease() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let alice = context("alice");
    let mut core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let spec = spec(&mut core, &alice);
    let first = core.queue_exchange(&alice, &spec).unwrap();
    assert!(first.created);
    let again = core.queue_exchange(&alice, &spec).unwrap();
    assert!(!again.created);
    assert_eq!(again.job.id, first.job.id);
    drop(core);
    let mut core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    let replay = core.queue_exchange(&alice, &spec).unwrap();
    assert!(!replay.created);
    assert_eq!(replay.job.id, first.job.id);
    assert_eq!(replay.job.state, JobState::OutcomeUnknown);
    assert!(core.blocked_group("bench-board-01").unwrap().is_some());
    let mut changed = spec.clone();
    changed.timeout_ms += 1;
    assert_eq!(
        core.queue_exchange(&alice, &changed),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
}

#[test]
fn execution_is_once_and_uses_exchange_policy() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let spec = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &spec).unwrap().job;
    let revoked = AccessContext::new(id("alice"), Role::Observer, id("revoked"));
    assert_eq!(
        core.queue_exchange(&revoked, &spec),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert!(core.start_exchange(&revoked, &job.id).is_err());
    core.start_exchange(&alice, &job.id).unwrap();
    let mut calls = 0;
    assert!(
        core.dispatch_exchange(&context("bob"), &job.id, || {
            calls += 1;
            Completion::SafeSuccess
        })
        .is_err()
    );
    let completed = core
        .dispatch_exchange(&alice, &job.id, || {
            calls += 1;
            Completion::SafeSuccess
        })
        .unwrap();
    assert_eq!(completed.state, JobState::Succeeded);
    assert!(
        core.dispatch_exchange(&alice, &job.id, || {
            calls += 1;
            Completion::SafeSuccess
        })
        .is_err()
    );
    assert_eq!(calls, 1);
    assert_eq!(core.exchange_spec(&alice, &job.id).unwrap(), spec);
    assert!(core.exchange_spec(&context("bob"), &job.id).is_err());
}

#[test]
fn dispatch_validation_expiry_settles_without_claim_or_callback() {
    let dir = tempfile::tempdir().unwrap();
    let clock = SharedClock::default();
    let alice = context("alice");
    let mut core = GatewayCore::open(&dir.path().join("db"), catalog(), clock.clone()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    clock.0.store(3600, std::sync::atomic::Ordering::SeqCst);
    let mut calls = 0;
    assert_eq!(
        core.dispatch_exchange(&alice, &job.id, || {
            calls += 1;
            Completion::SafeSuccess
        }),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert_eq!(calls, 0);
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Failed);
    let replay = core.queue_exchange(&alice, &request).unwrap();
    assert!(!replay.created);
    assert_eq!(replay.job.id, job.id);
    assert_eq!(replay.job.state, JobState::Failed);
    assert!(core.blocked_group("bench-board-01").unwrap().is_none());
    core.release(&alice, &request.lease_id).unwrap();
    let successor = spec(&mut core, &alice);
    assert_ne!(successor.lease_id, request.lease_id);
}

#[test]
fn revoked_owner_dispatch_settles_only_an_unclaimed_running_exchange() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let revoked = AccessContext::new(id("alice"), Role::Observer, id("revoked"));
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    assert_eq!(
        core.dispatch_exchange(&revoked, &job.id, || panic!("must not dispatch")),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Failed);
    assert_eq!(
        core.queue_exchange(&alice, &request).unwrap().job.state,
        JobState::Failed
    );
}

#[test]
fn dispatch_validation_cannot_settle_a_legacy_read_job() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core
        .queue_read(&alice, request.device_id.as_str(), &request.lease_id)
        .unwrap();
    core.start_read(&alice, &job.id).unwrap();
    assert_eq!(
        core.dispatch_exchange(&alice, &job.id, || panic!("must not dispatch")),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    assert_eq!(core.job(&alice, &job.id).unwrap().state, JobState::Running);
    core.complete_read(&alice, &job.id, Completion::SafeSuccess)
        .unwrap();
}

#[test]
fn failed_validation_settlement_audit_poisoning_preserves_recovery_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    drop(GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TRIGGER reject_finish BEFORE INSERT ON audit WHEN NEW.action = 'finished' BEGIN SELECT RAISE(ABORT, 'audit unavailable'); END;").unwrap();
    drop(db);
    let clock = SharedClock::default();
    let alice = context("alice");
    let mut core = GatewayCore::open(&path, catalog(), clock.clone()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    clock.0.store(3600, std::sync::atomic::Ordering::SeqCst);
    let mut called = false;
    let result = core.dispatch_exchange(&alice, &job.id, || {
        called = true;
        Completion::SafeSuccess
    });
    assert!(matches!(result, Err(error) if !matches!(error, JournalError::Domain(_))));
    assert!(!called);
    assert_eq!(core.job(&alice, &job.id), Err(JournalError::Unavailable));
    drop(core);
    let db = rusqlite::Connection::open(&path).unwrap();
    let state: String = db
        .query_row(
            "SELECT state FROM jobs WHERE id = ?1",
            [job.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "running");
    drop(db);
    let mut core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    assert_eq!(
        core.queue_exchange(&alice, &request).unwrap().job.state,
        JobState::OutcomeUnknown
    );
    assert!(core.blocked_group("bench-board-01").unwrap().is_some());
}

#[test]
fn dispatch_clock_poisoning_does_not_claim_known_safe_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let clock = SharedClock::default();
    clock.0.store(1, std::sync::atomic::Ordering::SeqCst);
    let alice = context("alice");
    let mut core = GatewayCore::open(&path, catalog(), clock.clone()).unwrap();
    ready(&mut core);
    let request = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &request).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    clock.0.store(0, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        core.dispatch_exchange(&alice, &job.id, || panic!("must not dispatch")),
        Err(JournalError::ClockInvalid)
    );
    assert_eq!(core.job(&alice, &job.id), Err(JournalError::Unavailable));
    drop(core);
    let mut core = GatewayCore::open(&path, catalog(), ManualClock::default()).unwrap();
    assert_eq!(
        core.queue_exchange(&alice, &request).unwrap().job.state,
        JobState::OutcomeUnknown
    );
    assert!(core.blocked_group("bench-board-01").unwrap().is_some());
}
