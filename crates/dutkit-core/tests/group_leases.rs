use dutkit_core::{
    clock::Clock,
    config::Config,
    gateway::{AccessContext, GatewayCore},
    policy::Role,
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
    storage::{Completion, JobState, JournalError, SafetyJournal},
};
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, TtlSeconds};
use std::{
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;

#[derive(Clone, Default)]
struct TestClock(Arc<AtomicU64>);

impl TestClock {
    fn set(&self, time: Duration) {
        self.0
            .store(time.as_nanos().try_into().unwrap(), Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.0.load(Ordering::SeqCst))
    }
}

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}
fn ctx(owner: &str, role: Role) -> AccessContext {
    AccessContext::new(id(owner), role, id(&format!("req-{owner}")))
}
fn alice() -> AccessContext {
    ctx("alice", Role::Tester)
}
fn ttl(seconds: u64) -> TtlSeconds {
    TtlSeconds::try_from(seconds).unwrap()
}
fn acquire(device: &str, seconds: u64) -> AcquireRequest {
    AcquireRequest {
        device_id: id(device),
        ttl_seconds: ttl(seconds),
    }
}
fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    )
}
fn database() -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
    let path = dir.path().join("runtime.sqlite");
    (dir, path)
}
fn ready(identity: &str) -> ObservationState {
    ObservationState::Ready {
        identity: DeviceIdentity::try_from(identity.to_owned()).unwrap(),
    }
}
fn observe_all(core: &mut GatewayCore<TestClock>) {
    for (device, identity) in [
        ("bench-uart-01", "mock-uart"),
        ("bench-probe-01", "mock-probe"),
        ("bench-usb-01", "mock-usb"),
    ] {
        core.observe(device, ready(identity)).unwrap();
    }
}
fn open(path: &std::path::Path, clock: TestClock) -> GatewayCore<TestClock> {
    let mut core = GatewayCore::open(path, catalog(), clock).unwrap();
    observe_all(&mut core);
    core
}

#[test]
fn inventory_ttl_does_not_hide_running_jobs_or_mutate_audit() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 15))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    clock.set(Duration::from_secs(15));
    let observer = ctx("observer", Role::Observer);
    let view = core.get_device(&observer, &id("bench-probe-01")).unwrap();
    assert!(!view.leased);
    assert!(view.executing);
    assert!(!view.reconciliation_required);
    // Neither inventory call is a lease transition, job settlement or audit event.
    core.list_devices(&observer, None).unwrap();
    assert_eq!(
        core.job(&alice(), &job.id).unwrap().state,
        JobState::Running
    );
    drop(core);
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    let audits = journal.audit_events().unwrap();
    assert_eq!(audits.len(), 3); // queue, start, startup recovery only
}

#[test]
fn inventory_fails_closed_after_clock_regression() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    clock.set(Duration::from_secs(10));
    core.list_devices(&alice(), None).unwrap();
    clock.set(Duration::from_secs(9));
    assert_eq!(
        core.get_device(&alice(), &id("bench-uart-01")),
        Err(JournalError::ClockInvalid)
    );
    clock.set(Duration::from_secs(11));
    assert_eq!(
        core.list_devices(&alice(), None),
        Err(JournalError::Unavailable)
    );
}

#[test]
fn acquire_snapshots_group_members_capabilities_generation_and_epoch() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    assert_eq!(lease.group_id.as_str(), "bench-board-01");
    assert_eq!(lease.deadline, Duration::from_secs(60));
    assert_eq!(lease.epoch, core.epoch());
    assert_eq!(
        lease
            .members
            .iter()
            .map(|member| member.device_id.as_str())
            .collect::<Vec<_>>(),
        ["bench-probe-01", "bench-uart-01"]
    );
    assert!(lease.members.iter().all(|member| member.generation == 1));
    assert_eq!(
        lease.members[0].capabilities,
        [dutkit_protocol::Capability::Status]
    );
    assert_eq!(
        core.acquire(&ctx("bob", Role::Tester), &acquire("bench-probe-01", 60)),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    assert!(core.acquire(&alice(), &acquire("bench-usb-01", 60)).is_ok());
}

#[test]
fn competing_interfaces_have_one_lease_winner() {
    let (_dir, path) = database();
    let core = Arc::new(Mutex::new(open(&path, TestClock::default())));
    let barrier = Arc::new(Barrier::new(2));
    let results = std::thread::scope(|scope| {
        let workers: Vec<_> = ["bench-uart-01", "bench-probe-01"]
            .into_iter()
            .map(|device| {
                let core = core.clone();
                let barrier = barrier.clone();
                scope.spawn(move || {
                    barrier.wait();
                    core.lock()
                        .unwrap()
                        .acquire(&ctx(device, Role::Tester), &acquire(device, 60))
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
}

#[test]
fn policy_known_ids_and_readiness_are_required_before_acquire() {
    let (_dir, path) = database();
    let mut core = GatewayCore::open(&path, catalog(), TestClock::default()).unwrap();
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::DeviceOffline))
    );
    observe_all(&mut core);
    for role in [Role::Observer, Role::Operator] {
        assert_eq!(
            core.acquire(&ctx("alice", role), &acquire("bench-uart-01", 60)),
            Err(JournalError::Domain(ErrorCode::Forbidden))
        );
    }
    assert_eq!(
        core.acquire(&alice(), &acquire("unknown", 60)),
        Err(JournalError::Domain(ErrorCode::NotFound))
    );
    assert!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60))
            .is_ok()
    );
}

#[test]
fn lease_ids_never_authorize_foreign_renew_release_or_read() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let bob = ctx("bob", Role::Tester);
    assert_eq!(
        core.renew(&bob, &lease.lease_id, ttl(60)),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        core.release(&bob, &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        core.queue_read(&bob, "bench-uart-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        core.renew(&alice(), &id("unknown"), ttl(60)),
        Err(JournalError::Domain(ErrorCode::NotFound))
    );
    assert!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id)
            .is_ok()
    );
}

#[test]
fn renewed_deadline_is_from_now_and_exact_boundary_expires_without_sleep() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 15))
        .unwrap();
    clock.set(Duration::from_secs(14));
    let renewed = core.renew(&alice(), &lease.lease_id, ttl(15)).unwrap();
    assert_eq!(renewed.deadline, Duration::from_secs(29));
    clock.set(Duration::from_secs(29) - Duration::from_nanos(1));
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-probe-01", 60)),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    clock.set(Duration::from_secs(29));
    assert_eq!(
        core.renew(&alice(), &lease.lease_id, ttl(60)),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    let next = core
        .acquire(&alice(), &acquire("bench-probe-01", 60))
        .unwrap();
    assert_ne!(next.lease_id, lease.lease_id);
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
}

#[test]
fn release_is_idempotent_and_does_not_touch_a_successor_lease() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    core.release(&alice(), &lease.lease_id).unwrap();
    let next = core
        .acquire(&ctx("bob", Role::Tester), &acquire("bench-probe-01", 60))
        .unwrap();
    core.release(&alice(), &lease.lease_id).unwrap();
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    assert!(
        core.renew(&ctx("bob", Role::Tester), &next.lease_id, ttl(60))
            .is_ok()
    );
}

#[test]
fn current_role_and_per_member_capabilities_are_checked_at_queue_and_start() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-probe-01", 60))
        .unwrap();
    assert_eq!(
        core.queue_read(&alice(), "bench-probe-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        core.queue_read(&alice(), "bench-usb-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    assert_eq!(
        core.start_read(&ctx("alice", Role::Observer), &job.id),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        core.renew(&ctx("alice", Role::Observer), &lease.lease_id, ttl(60)),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(core.job(&alice(), &job.id).unwrap().state, JobState::Queued);
    core.cancel_read(&ctx("alice", Role::Observer), &job.id)
        .unwrap();
    // Permission downgrade must not prevent a safe owner-only release/cancel.
    core.release(&ctx("alice", Role::Observer), &lease.lease_id)
        .unwrap();
}

#[test]
fn expiration_or_release_does_not_free_running_work() {
    for release in [false, true] {
        let (_dir, path) = database();
        let clock = TestClock::default();
        let mut core = open(&path, clock.clone());
        let lease = core
            .acquire(&alice(), &acquire("bench-uart-01", 15))
            .unwrap();
        let job = core
            .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
            .unwrap();
        core.start_read(&alice(), &job.id).unwrap();
        if release {
            core.release(&alice(), &lease.lease_id).unwrap();
        } else {
            clock.set(Duration::from_secs(15));
        }
        assert_eq!(
            core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
            Err(JournalError::Domain(ErrorCode::LeaseExpired))
        );
        assert_eq!(
            core.acquire(&ctx("bob", Role::Tester), &acquire("bench-probe-01", 60)),
            Err(JournalError::Domain(ErrorCode::Busy))
        );
        assert!(core.acquire(&alice(), &acquire("bench-usb-01", 60)).is_ok());
        core.complete_read(&alice(), &job.id, Completion::SafeSuccess)
            .unwrap();
        assert!(
            core.acquire(&ctx("bob", Role::Tester), &acquire("bench-probe-01", 60))
                .is_ok()
        );
    }
}

#[test]
fn expired_queued_work_cannot_start_and_must_be_explicitly_canceled() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 15))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    clock.set(Duration::from_secs(15));
    assert_eq!(
        core.start_read(&alice(), &job.id),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-probe-01", 60)),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    core.cancel_read(&alice(), &job.id).unwrap();
    assert!(
        core.acquire(&alice(), &acquire("bench-probe-01", 60))
            .is_ok()
    );
}

#[test]
fn identity_change_of_any_member_invalidates_the_whole_lease() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    assert_eq!(core.observe("bench-uart-01", ready("mock-uart")), Ok(false));
    core.observe("bench-probe-01", ObservationState::Offline)
        .unwrap();
    core.observe("bench-probe-01", ready("mock-probe")).unwrap();
    assert_eq!(
        core.renew(&alice(), &lease.lease_id, ttl(60)),
        Err(JournalError::Domain(ErrorCode::IdentityChanged))
    );
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::IdentityChanged))
    );
    assert!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60))
            .is_ok()
    );
}

#[test]
fn hotplug_during_work_blocks_group_even_after_replug_and_late_completion() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    core.observe("bench-probe-01", ready("mock-other-probe"))
        .unwrap();
    core.observe("bench-probe-01", ready("mock-probe")).unwrap();
    assert_eq!(
        core.job(&alice(), &job.id).unwrap().state,
        JobState::OutcomeUnknown
    );
    assert_eq!(
        core.complete_read(&alice(), &job.id, Completion::SafeSuccess),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
    core.release(&alice(), &lease.lease_id).unwrap();
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
    drop(core);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
}

#[test]
fn cleanup_failure_outlives_expiration_release_and_restart() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 15))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    core.complete_read(&alice(), &job.id, Completion::CleanupFailed)
        .unwrap();
    clock.set(Duration::from_secs(600));
    core.release(&alice(), &lease.lease_id).unwrap();
    drop(core);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-probe-01", 60)),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
}

#[test]
fn restart_invalidates_old_lease_even_if_clock_and_identity_generations_repeat() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    drop(core);
    let mut core = open(&path, TestClock::default());
    assert_ne!(core.epoch(), lease.epoch);
    assert_eq!(
        core.renew(&alice(), &lease.lease_id, ttl(60)),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert_ne!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60))
            .unwrap()
            .lease_id,
        lease.lease_id
    );
}

#[test]
fn backward_clock_poisoning_cannot_extend_or_revive_leases() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    clock.set(Duration::from_secs(10));
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    clock.set(Duration::from_secs(9));
    assert_eq!(
        core.renew(&alice(), &lease.lease_id, ttl(60)),
        Err(JournalError::ClockInvalid)
    );
    clock.set(Duration::from_secs(10));
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Unavailable)
    );
}

#[test]
fn failed_lease_audit_rolls_back_and_does_not_create_authority() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_lease BEFORE INSERT ON lease_audit BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Unavailable)
    );
    drop(core);
    let connection = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM leases", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM lease_audit", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn release_racing_start_never_makes_the_group_available_during_work() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    let core = Arc::new(Mutex::new(core));
    let barrier = Arc::new(Barrier::new(2));
    let start = std::thread::scope(|scope| {
        let core_start = core.clone();
        let barrier_start = barrier.clone();
        let job_id = &job.id;
        let start = scope.spawn(move || {
            barrier_start.wait();
            core_start.lock().unwrap().start_read(&alice(), job_id)
        });
        let core_release = core.clone();
        let lease_id = &lease.lease_id;
        let release = scope.spawn(move || {
            barrier.wait();
            core_release.lock().unwrap().release(&alice(), lease_id)
        });
        release.join().unwrap().unwrap();
        start.join().unwrap()
    });
    let mut core = core.lock().unwrap();
    assert_eq!(
        core.acquire(&ctx("bob", Role::Tester), &acquire("bench-probe-01", 60)),
        Err(JournalError::Domain(ErrorCode::Busy))
    );
    match start {
        Ok(()) => core
            .complete_read(&alice(), &job.id, Completion::SafeSuccess)
            .unwrap(),
        Err(JournalError::Domain(ErrorCode::LeaseExpired)) => {
            core.cancel_read(&alice(), &job.id).unwrap()
        }
        result => panic!("unexpected serialized start: {result:?}"),
    }
    assert!(
        core.acquire(&ctx("bob", Role::Tester), &acquire("bench-probe-01", 60))
            .is_ok()
    );
}

#[test]
fn hotplug_racing_start_always_retains_uncertainty() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    let core = Arc::new(Mutex::new(core));
    let barrier = Arc::new(Barrier::new(2));
    let start = std::thread::scope(|scope| {
        let core_start = core.clone();
        let barrier_start = barrier.clone();
        let job_id = &job.id;
        let start = scope.spawn(move || {
            barrier_start.wait();
            core_start.lock().unwrap().start_read(&alice(), job_id)
        });
        let core_hotplug = core.clone();
        let hotplug = scope.spawn(move || {
            barrier.wait();
            core_hotplug
                .lock()
                .unwrap()
                .observe("bench-probe-01", ObservationState::Offline)
        });
        hotplug.join().unwrap().unwrap();
        start.join().unwrap()
    });
    assert!(matches!(
        start,
        Ok(()) | Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    ));
    let mut core = core.lock().unwrap();
    assert_eq!(
        core.job(&alice(), &job.id).unwrap().state,
        JobState::OutcomeUnknown
    );
    core.observe("bench-probe-01", ready("mock-probe")).unwrap();
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
}

#[test]
fn failed_observation_commit_poisoning_prevents_stale_identity_use() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_observation BEFORE INSERT ON audit WHEN NEW.action = 'observation_changed' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    assert_eq!(
        core.observe("bench-probe-01", ObservationState::Offline),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        core.complete_read(&alice(), &job.id, Completion::SafeSuccess),
        Err(JournalError::Unavailable)
    );
    drop(core);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
}

#[test]
fn failed_expiry_audit_stops_runtime_and_cannot_renew_or_revive_authority() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_expiry BEFORE INSERT ON lease_audit WHEN NEW.action = 'expired' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 15))
        .unwrap();
    clock.set(Duration::from_secs(15));
    assert_eq!(
        core.renew(&alice(), &lease.lease_id, ttl(60)),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Unavailable)
    );
    drop(core);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60))
            .is_ok()
    );
}

#[test]
fn failed_job_lease_binding_rolls_back_job_and_job_audit_together() {
    let (_dir, path) = database();
    drop(SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_binding BEFORE INSERT ON lease_jobs BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    assert_eq!(
        core.queue_read(&alice(), "bench-uart-01", &lease.lease_id),
        Err(JournalError::Unavailable)
    );
    drop(core);
    let connection = rusqlite::Connection::open(&path).unwrap();
    for table in ["jobs", "audit", "lease_jobs"] {
        // The table names are fixed test literals, not product/user input.
        assert_eq!(
            connection
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[test]
fn lease_and_job_recovery_roll_back_as_one_startup_transaction() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let epoch = core.epoch();
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    drop(core);
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_lease_recovery BEFORE INSERT ON lease_audit WHEN NEW.action = 'recovered' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    assert!(matches!(
        GatewayCore::open(&path, catalog(), TestClock::default()),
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
            .query_row("SELECT state FROM leases", [], |row| row
                .get::<_, String>(0))
            .unwrap(),
        "active"
    );
    assert_eq!(
        connection
            .query_row("SELECT state FROM jobs", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "running"
    );
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM blocks", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    connection
        .execute_batch("DROP TRIGGER reject_lease_recovery;")
        .unwrap();
    drop(connection);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.job(&alice(), &job.id).unwrap().state,
        JobState::OutcomeUnknown
    );
    assert_eq!(
        core.renew(&alice(), &lease.lease_id, ttl(60)),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 60)),
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
}

#[test]
fn clocks_outside_storage_range_fail_closed_before_creating_authority() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    clock.set(Duration::from_nanos(u64::MAX));
    assert!(matches!(
        GatewayCore::open(&path, catalog(), clock),
        Err(JournalError::ClockInvalid)
    ));
    assert!(!path.exists());
    let clock = TestClock::default();
    clock.set(Duration::from_nanos(i64::MAX as u64 - 1));
    let mut core = open(&path, clock);
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 15)),
        Err(JournalError::ClockInvalid)
    );
    assert_eq!(
        core.acquire(&alice(), &acquire("bench-uart-01", 15)),
        Err(JournalError::Unavailable)
    );
}

#[test]
fn lease_audit_is_atomic_metadata_and_recovery_is_not_duplicated() {
    use dutkit_core::gateway::{LeaseAuditAction, LeaseState};
    let (_dir, path) = database();
    let clock = TestClock::default();
    let mut core = open(&path, clock.clone());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    clock.set(Duration::from_secs(10));
    core.renew(&alice(), &lease.lease_id, ttl(60)).unwrap();
    core.release(&alice(), &lease.lease_id).unwrap();
    core.release(&alice(), &lease.lease_id).unwrap();
    let events = core.lease_audit_events().unwrap();
    assert_eq!(
        events.iter().map(|event| event.action).collect::<Vec<_>>(),
        [
            LeaseAuditAction::Acquired,
            LeaseAuditAction::Renewed,
            LeaseAuditAction::Released
        ]
    );
    assert_eq!(events.last().unwrap().result, LeaseState::Released);
    for event in &events {
        assert_eq!(event.principal_id, Some(id("alice")));
        assert_eq!(event.request_id, Some(id("req-alice")));
        assert!(event.timestamp_unix_ms > 0);
        assert_eq!(event.lease_id, lease.lease_id);
    }
    let text = format!("{events:?}");
    assert!(!text.contains("/dev/"));
    assert!(!text.contains("mock-uart"));
    core.acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    drop(core);
    for _ in 0..2 {
        let core = open(&path, TestClock::default());
        let events = core.lease_audit_events().unwrap();
        let recovered: Vec<_> = events
            .iter()
            .filter(|event| event.action == LeaseAuditAction::Recovered)
            .collect();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].principal_id, None);
        assert_eq!(recovered[0].result, LeaseState::Restarted);
    }
}

#[test]
fn schema_one_is_rejected_without_automatic_migration_or_data_loss() {
    let (_dir, path) = database();
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection
        .pragma_update(None, "application_id", i32::from_be_bytes(*b"DTKT"))
        .unwrap();
    connection.pragma_update(None, "user_version", 1).unwrap();
    connection.execute_batch("CREATE TABLE retained_data (value TEXT); INSERT INTO retained_data VALUES ('preserve');").unwrap();
    drop(connection);
    let before = std::fs::read(&path).unwrap();
    assert!(matches!(
        GatewayCore::open(&path, catalog(), TestClock::default()),
        Err(JournalError::IncompatibleDatabase)
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn dispatch_checks_ttl_again_after_validation_commit_before_calling_adapter() {
    struct CommitLatencyClock {
        calls: Arc<AtomicU64>,
        expire_at: Arc<AtomicU64>,
    }
    impl Clock for CommitLatencyClock {
        fn elapsed(&self) -> Duration {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if call >= self.expire_at.load(Ordering::SeqCst) {
                Duration::from_secs(15)
            } else {
                Duration::ZERO
            }
        }
    }
    let (_dir, path) = database();
    let calls = Arc::new(AtomicU64::new(0));
    let expire_at = Arc::new(AtomicU64::new(u64::MAX));
    let mut core = GatewayCore::open(
        &path,
        catalog(),
        CommitLatencyClock {
            calls: calls.clone(),
            expire_at: expire_at.clone(),
        },
    )
    .unwrap();
    for (device, identity) in [
        ("bench-uart-01", "mock-uart"),
        ("bench-probe-01", "mock-probe"),
    ] {
        core.observe(device, ready(identity)).unwrap();
    }
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 15))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    // First sample in dispatch is valid; the sample after its commit reaches TTL.
    expire_at.store(calls.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
    let mut attempted = false;
    assert_eq!(
        core.dispatch_read(&alice(), &job.id, || {
            attempted = true;
            Ok(vec![1])
        }),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert!(!attempted);
    // The trusted worker knows dispatch did not occur and can safely settle it.
    core.complete_read(&alice(), &job.id, Completion::SafeFailure)
        .unwrap();
}

#[test]
fn dispatch_callback_rechecks_owner_and_current_role_before_io() {
    let (_dir, path) = database();
    let mut core = open(&path, TestClock::default());
    let lease = core
        .acquire(&alice(), &acquire("bench-uart-01", 60))
        .unwrap();
    let job = core
        .queue_read(&alice(), "bench-uart-01", &lease.lease_id)
        .unwrap();
    core.start_read(&alice(), &job.id).unwrap();
    let mut attempts = 0;
    for context in [ctx("bob", Role::Tester), ctx("alice", Role::Observer)] {
        assert_eq!(
            core.dispatch_read(&context, &job.id, || {
                attempts += 1;
                Ok(vec![0, 255])
            }),
            Err(JournalError::Domain(ErrorCode::Forbidden))
        );
    }
    assert_eq!(attempts, 0);
    assert_eq!(
        core.dispatch_read(&alice(), &job.id, || {
            attempts += 1;
            Ok(vec![0, 255])
        })
        .unwrap(),
        Ok(vec![0, 255])
    );
    assert_eq!(attempts, 1);
    core.complete_read(&alice(), &job.id, Completion::SafeSuccess)
        .unwrap();
}
