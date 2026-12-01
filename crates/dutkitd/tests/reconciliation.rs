use dutkit_core::{
    clock::Clock,
    config::Config,
    gateway::AccessContext,
    policy::Role,
    resources::DeviceCatalog,
    storage::{AuditAction, JobState, JournalContext, JournalError, SafetyJournal},
};
use dutkit_hardware::MockFault;
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, ReadLimit, TtlSeconds};
use dutkitd::worker::{FixtureReadRequest, MockDevice, MockWorker, WorkerError};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;

#[derive(Clone, Default)]
struct TestClock(Arc<AtomicU64>);
impl Clock for TestClock {
    fn elapsed(&self) -> Duration {
        Duration::from_secs(self.0.load(Ordering::SeqCst))
    }
}

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}
fn local_context() -> JournalContext {
    JournalContext::new(id("local-operator"), id("explicit-plan-approval"))
}
fn alice() -> AccessContext {
    AccessContext::new(id("alice"), Role::Tester, id("req-alice"))
}
fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.yaml")).unwrap(),
    )
}
fn devices() -> Vec<MockDevice> {
    vec![
        MockDevice::new(id("bench-uart-01"), "mock-uart".into(), vec![1, 2]),
        MockDevice::new(id("bench-probe-01"), "mock-probe".into(), vec![]),
        MockDevice::new(id("bench-usb-01"), "mock-usb".into(), vec![]),
    ]
}
fn database() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
    let path = dir.path().join("runtime.sqlite");
    (dir, path)
}

fn seed_unfinished(path: &Path) -> Id {
    let mut journal = SafetyJournal::open(path, catalog()).unwrap();
    let ctx = JournalContext::new(id("alice"), id("original-job"));
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    job.id
}

async fn start(path: &Path, fixtures: Vec<MockDevice>) -> MockWorker {
    MockWorker::start(
        path.to_owned(),
        catalog(),
        TestClock::default(),
        fixtures,
        8,
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn local_recovery_after_restart_is_audited_and_keeps_unknown_job_history() {
    let (_dir, path) = database();
    let original = seed_unfinished(&path);
    let worker = start(&path, devices()).await;
    let control = worker.control();
    let plan = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    let block = plan.block().clone();
    assert_eq!(
        control
            .confirm_reconciliation(plan.clone(), local_context())
            .await
            .unwrap(),
        block
    );
    assert!(
        control
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(control.attempts(id("bench-uart-01")).await.unwrap(), 0);
    assert_eq!(
        worker
            .client()
            .job(alice(), original.clone())
            .await
            .unwrap()
            .state,
        JobState::OutcomeUnknown
    );
    // Applied plans cannot be replayed, even before another block is created.
    assert!(
        control
            .confirm_reconciliation(plan, local_context())
            .await
            .is_err()
    );
    worker.shutdown().await.unwrap();

    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert!(journal.blocked_group("bench-board-01").unwrap().is_none());
    let events = journal.audit_events().unwrap();
    let recovery: Vec<_> = events
        .iter()
        .filter(|event| event.action == AuditAction::Recovered && event.principal_id.is_some())
        .collect();
    assert_eq!(recovery.len(), 1);
    assert_eq!(recovery[0].request_id, Some(id("explicit-plan-approval")));
    assert_eq!(recovery[0].principal_id, Some(id("local-operator")));
    assert_eq!(recovery[0].job_id, original);
    assert_eq!(recovery[0].result, JobState::OutcomeUnknown);
}

#[tokio::test(flavor = "current_thread")]
async fn restart_invalidates_prepared_confirmation_until_a_fresh_plan_is_displayed() {
    let (_dir, path) = database();
    seed_unfinished(&path);
    let worker = start(&path, devices()).await;
    let old = worker
        .control()
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    worker.shutdown().await.unwrap();
    let worker = start(&path, devices()).await;
    let control = worker.control();
    assert!(
        control
            .confirm_reconciliation(old.clone(), local_context())
            .await
            .is_err()
    );
    assert_eq!(
        control
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .as_ref(),
        Some(old.block())
    );
    let fresh = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    control
        .confirm_reconciliation(fresh, local_context())
        .await
        .unwrap();
    worker.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn all_faults_on_uart_and_non_uart_siblings_prevent_stop_confirmation() {
    let (_dir, path) = database();
    seed_unfinished(&path);
    let worker = start(&path, devices()).await;
    let control = worker.control();
    let plan = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    for member in ["bench-uart-01", "bench-probe-01"] {
        for fault in [
            MockFault::Offline,
            MockFault::Timeout,
            MockFault::OutcomeUnknown,
        ] {
            control.set_fault(id(member), Some(fault)).await.unwrap();
            assert!(
                control
                    .confirm_reconciliation(plan.clone(), local_context())
                    .await
                    .is_err()
            );
            assert_eq!(
                control
                    .blocked_group(id("bench-board-01"))
                    .await
                    .unwrap()
                    .as_ref(),
                Some(plan.block())
            );
            control.set_fault(id(member), None).await.unwrap();
        }
    }
    control
        .confirm_reconciliation(plan, local_context())
        .await
        .unwrap();
    assert_eq!(control.attempts(id("bench-uart-01")).await.unwrap(), 0);
    worker.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn missing_group_fixture_fails_closed_even_when_other_interface_is_ready() {
    for missing in ["bench-uart-01", "bench-probe-01"] {
        let (_dir, path) = database();
        seed_unfinished(&path);
        let mut fixtures = devices();
        fixtures.remove(if missing == "bench-uart-01" { 0 } else { 1 });
        let worker = start(&path, fixtures).await;
        let control = worker.control();
        let plan = control
            .prepare_reconciliation(id("bench-board-01"))
            .await
            .unwrap();
        assert_eq!(
            control
                .confirm_reconciliation(plan.clone(), local_context())
                .await,
            Err(WorkerError::Core(JournalError::Domain(
                ErrorCode::DeviceOffline
            )))
        );
        assert_eq!(
            control
                .blocked_group(id("bench-board-01"))
                .await
                .unwrap()
                .as_ref(),
            Some(plan.block())
        );
        worker.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "current_thread")]
async fn stale_revision_cannot_clear_a_subsequent_unknown_operation() {
    let (_dir, path) = database();
    let original = seed_unfinished(&path);
    let worker = start(&path, devices()).await;
    let control = worker.control();
    let old = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    control
        .confirm_reconciliation(old.clone(), local_context())
        .await
        .unwrap();
    let client = worker.client();
    let lease = client
        .acquire(
            alice(),
            AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: TtlSeconds::try_from(15).unwrap(),
            },
        )
        .await
        .unwrap();
    control
        .set_fault(id("bench-uart-01"), Some(MockFault::OutcomeUnknown))
        .await
        .unwrap();
    let result = client
        .read(
            alice(),
            FixtureReadRequest {
                device_id: id("bench-uart-01"),
                lease_id: lease.lease_id,
                limit: ReadLimit::try_from(1).unwrap(),
            },
        )
        .await;
    let new_job = match result {
        Err(WorkerError::ReadFailed {
            job_id,
            code: ErrorCode::OutcomeUnknown,
        }) => job_id,
        other => panic!("expected uncertain read, got {other:?}"),
    };
    control.set_fault(id("bench-uart-01"), None).await.unwrap();
    let fresh = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    assert!(fresh.block().revision > old.block().revision);
    assert!(
        control
            .confirm_reconciliation(old, local_context())
            .await
            .is_err()
    );
    assert_eq!(
        control
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .as_ref(),
        Some(fresh.block())
    );
    control
        .confirm_reconciliation(fresh, local_context())
        .await
        .unwrap();
    for job in [original, new_job] {
        assert_eq!(
            client.job(alice(), job).await.unwrap().state,
            JobState::OutcomeUnknown
        );
    }
    assert_eq!(control.attempts(id("bench-uart-01")).await.unwrap(), 1);
    worker.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn recovery_audit_failure_rolls_back_and_poisons_core() {
    let (_dir, path) = database();
    seed_unfinished(&path);
    let sql = rusqlite::Connection::open(&path).unwrap();
    sql.execute_batch("CREATE TRIGGER fail_local_recovery BEFORE INSERT ON audit WHEN NEW.principal_id = 'local-operator' BEGIN SELECT RAISE(ABORT, 'injected recovery audit failure'); END;").unwrap();
    drop(sql);
    let worker = start(&path, devices()).await;
    let control = worker.control();
    let plan = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    assert_eq!(
        control
            .confirm_reconciliation(plan.clone(), local_context())
            .await,
        Err(WorkerError::Core(JournalError::Unavailable))
    );
    assert!(matches!(
        control.prepare_reconciliation(id("bench-board-01")).await,
        Err(WorkerError::Core(JournalError::Unavailable))
    ));
    worker.shutdown().await.unwrap();
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.blocked_group("bench-board-01").unwrap().as_ref(),
        Some(plan.block())
    );
    assert!(
        journal
            .audit_events()
            .unwrap()
            .iter()
            .all(|event| event.principal_id != Some(id("local-operator")))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn clock_regression_cannot_bypass_reconciliation_health_guard() {
    let (_dir, path) = database();
    seed_unfinished(&path);
    let clock = TestClock::default();
    clock.0.store(10, Ordering::SeqCst);
    let worker = MockWorker::start(path.clone(), catalog(), clock.clone(), devices(), 8)
        .await
        .unwrap();
    let control = worker.control();
    let plan = control
        .prepare_reconciliation(id("bench-board-01"))
        .await
        .unwrap();
    clock.0.store(9, Ordering::SeqCst);
    assert_eq!(
        control
            .confirm_reconciliation(plan.clone(), local_context())
            .await,
        Err(WorkerError::Core(JournalError::ClockInvalid))
    );
    clock.0.store(11, Ordering::SeqCst);
    assert!(matches!(
        control.prepare_reconciliation(id("bench-board-01")).await,
        Err(WorkerError::Core(JournalError::Unavailable))
    ));
    worker.shutdown().await.unwrap();
    let journal = SafetyJournal::open(&path, catalog()).unwrap();
    assert_eq!(
        journal.blocked_group("bench-board-01").unwrap().as_ref(),
        Some(plan.block())
    );
}
