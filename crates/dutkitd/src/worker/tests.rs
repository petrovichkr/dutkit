use super::*;
use dispatch::{Stage, TestHook};
use dutkit_core::{config::Config, policy::Role};
use dutkit_protocol::ReadLimit;
use std::{sync::atomic::AtomicU64, time::Duration};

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
fn context() -> AccessContext {
    AccessContext::new(id("alice"), Role::Tester, id("req-alice"))
}
fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../../config/lab.example.yaml")).unwrap(),
    )
}
fn fixtures() -> Vec<MockDevice> {
    vec![MockDevice::new(
        id("bench-uart-01"),
        "mock-uart".into(),
        vec![0, 255, 1],
    )]
}
fn database() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
    let path = dir.path().join("runtime.sqlite");
    (dir, path)
}
fn request(lease_id: Id) -> FixtureReadRequest {
    FixtureReadRequest {
        device_id: id("bench-uart-01"),
        lease_id,
        limit: ReadLimit::try_from(2).unwrap(),
    }
}
async fn lease(worker: &MockWorker) -> Id {
    worker
        .client()
        .acquire(
            context(),
            AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: TtlSeconds::try_from(15).unwrap(),
            },
        )
        .await
        .unwrap()
        .lease_id
}
fn pause(
    stage: Stage,
) -> (
    TestHook,
    oneshot::Receiver<u64>,
    std::sync::mpsc::Sender<()>,
) {
    let (entered, receive) = oneshot::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    (
        TestHook::Pause {
            stage,
            entered,
            resume: wait,
        },
        receive,
        resume,
    )
}

#[tokio::test(flavor = "current_thread")]
async fn queued_authenticated_reads_revalidate_revocation_and_role_generation_before_core() {
    use crate::auth::CredentialAuthority;
    for downgrade in [false, true] {
        let (_dir, path) = database();
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id("alice"), Role::Tester).unwrap();
        let worker = MockWorker::start_authenticated(
            path.clone(),
            catalog(),
            TestClock::default(),
            fixtures(),
            8,
            authority.authenticator(),
        )
        .await
        .unwrap();
        let lease = lease(&worker).await;
        let client = worker.authenticated_client(credential.clone()).unwrap();
        let (hook, entered, resume) = pause(Stage::Read);
        worker.control().install_hook(hook).await.unwrap();
        // A trusted-local turn occupies the worker without holding auth's lock,
        // allowing a deterministic mutation while the authenticated turn queues.
        let first = worker
            .client()
            .submit_read(context(), request(lease.clone()))
            .unwrap();
        assert_eq!(entered.await.unwrap(), 1);
        let queued = client
            .submit_read(id("queued"), request(lease.clone()))
            .unwrap();
        if downgrade {
            authority.change_role(&credential, Role::Observer).unwrap();
        } else {
            authority.revoke(&credential).unwrap();
        }
        resume.send(()).unwrap();
        first.receive().await.unwrap();
        assert_eq!(
            queued.receive().await,
            Err(WorkerError::Core(JournalError::Domain(
                ErrorCode::Unauthorized
            )))
        );
        if downgrade {
            assert_eq!(
                client.read(id("fresh-observer"), request(lease)).await,
                Err(WorkerError::Core(JournalError::Domain(
                    ErrorCode::Forbidden
                )))
            );
        }
        assert_eq!(
            worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
            1
        );
        let db = rusqlite::Connection::open(path).unwrap();
        let jobs: u64 = db
            .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            jobs, 1,
            "rejected auth must not create even a queued core job"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn authenticated_admission_never_blocks_executor_on_running_auth_turn() {
    use crate::auth::CredentialAuthority;
    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path,
        catalog(),
        TestClock::default(),
        fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let lease = lease(&worker).await;
    let client = worker.authenticated_client(credential).unwrap();
    let (hook, entered, resume) = pause(Stage::Read);
    worker.control().install_hook(hook).await.unwrap();
    let first = client
        .submit_read(id("first"), request(lease.clone()))
        .unwrap();
    assert_eq!(entered.await.unwrap(), 1);
    assert!(matches!(
        client.submit_read(id("second"), request(lease)),
        Err(WorkerError::Core(JournalError::Unavailable))
    ));
    resume.send(()).unwrap();
    first.receive().await.unwrap();
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        1
    );
}

#[tokio::test(flavor = "current_thread")]
async fn full_mailbox_rejects_without_dispatch_and_shutdown_drains_admitted_reads() {
    let (_dir, path) = database();
    let worker = MockWorker::start(path, catalog(), TestClock::default(), fixtures(), 1)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    let client = worker.client();
    let (hook, entered, resume) = pause(Stage::Queued);
    worker.control().install_hook(hook).await.unwrap();
    let first = client
        .submit_read(context(), request(lease.clone()))
        .unwrap();
    assert_eq!(entered.await.unwrap(), 0);
    let second = client
        .submit_read(context(), request(lease.clone()))
        .unwrap();
    assert!(matches!(
        client.submit_read(context(), request(lease)),
        Err(WorkerError::Core(JournalError::Domain(
            ErrorCode::RateLimited
        )))
    ));
    worker.endpoint.stop(); // Full mailbox cannot prevent the stop wakeup/drain.
    assert_eq!(
        client.release(context(), id("unknown")).await,
        Err(WorkerError::Closed)
    );
    resume.send(()).unwrap();
    first.receive().await.unwrap();
    second.receive().await.unwrap();
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        2
    );
}

#[tokio::test(flavor = "current_thread")]
async fn expiry_while_queued_or_after_start_never_calls_the_adapter() {
    for (stage, terminal) in [(Stage::Queued, "canceled"), (Stage::Started, "failed")] {
        let (_dir, path) = database();
        let clock = TestClock::default();
        let worker = MockWorker::start(path.clone(), catalog(), clock.clone(), fixtures(), 8)
            .await
            .unwrap();
        let lease = lease(&worker).await;
        let (hook, entered, resume) = pause(stage);
        worker.control().install_hook(hook).await.unwrap();
        let pending = worker
            .client()
            .submit_read(context(), request(lease))
            .unwrap();
        assert_eq!(entered.await.unwrap(), 0);
        clock.0.store(15, Ordering::SeqCst);
        resume.send(()).unwrap();
        assert_eq!(
            pending.receive().await,
            Err(WorkerError::Core(JournalError::Domain(
                ErrorCode::LeaseExpired
            )))
        );
        assert_eq!(
            worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
            0
        );
        let connection = rusqlite::Connection::open(path).unwrap();
        assert_eq!(
            connection
                .query_row("SELECT state FROM jobs", [], |row| row.get::<_, String>(0))
                .unwrap(),
            terminal
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn unexpected_backend_identity_after_start_blocks_without_read_attempt() {
    let (_dir, path) = database();
    let worker = MockWorker::start(path, catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    worker
        .control()
        .install_hook(TestHook::IdentityDrift {
            stage: Stage::Started,
            device: id("bench-uart-01"),
            identity: "unexpected-mock".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        worker.client().read(context(), request(lease)).await,
        Err(WorkerError::Core(JournalError::Domain(
            ErrorCode::OutcomeUnknown
        )))
    );
    assert!(
        worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_loss_after_read_before_completion_never_replays_and_keeps_recovery_block() {
    let (_dir, path) = database();
    let worker = MockWorker::start(path.clone(), catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    let (entered, receive) = oneshot::channel();
    worker
        .control()
        .install_hook(TestHook::Crash {
            stage: Stage::Read,
            entered,
        })
        .await
        .unwrap();
    let pending = worker
        .client()
        .submit_read(context(), request(lease))
        .unwrap();
    assert_eq!(receive.await.unwrap(), 1);
    assert_eq!(pending.receive().await, Err(WorkerError::OutcomeUnknown));
    assert_eq!(worker.shutdown().await, Err(WorkerError::OutcomeUnknown));
    let worker = MockWorker::start(path, catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    assert!(
        worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_reply_after_completion_does_not_repeat_or_undo_the_read() {
    let (_dir, path) = database();
    let worker = MockWorker::start(path.clone(), catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    let (hook, entered, resume) = pause(Stage::Committed);
    worker.control().install_hook(hook).await.unwrap();
    let pending = worker
        .client()
        .submit_read(context(), request(lease))
        .unwrap();
    assert_eq!(entered.await.unwrap(), 1);
    drop(pending);
    resume.send(()).unwrap();
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        1
    );
    let connection = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        connection
            .query_row("SELECT state FROM jobs", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "succeeded"
    );
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM jobs", [], |row| row.get::<_, u64>(0))
            .unwrap(),
        1
    );
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_owner_never_blocks_async_executor_and_still_drains_work() {
    let (_dir, path) = database();
    let mut worker = MockWorker::start(path, catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    let client = worker.client();
    let (hook, entered, resume) = pause(Stage::Queued);
    worker.control().install_hook(hook).await.unwrap();
    let pending = client.submit_read(context(), request(lease)).unwrap();
    entered.await.unwrap();
    let finished = worker.finished.take().unwrap();
    drop(worker); // Cannot wait for this test's still-paused worker thread.
    assert_eq!(
        client.release(context(), id("unknown")).await,
        Err(WorkerError::Closed)
    );
    resume.send(()).unwrap();
    pending.receive().await.unwrap();
    assert_eq!(finished.await.unwrap().read_attempts["bench-uart-01"], 1);
}

#[tokio::test(flavor = "current_thread")]
async fn failed_completion_commit_emits_no_payload_and_requires_restart_recovery() {
    let (_dir, path) = database();
    drop(dutkit_core::storage::SafetyJournal::open(&path, catalog()).unwrap());
    let connection = rusqlite::Connection::open(&path).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_finish BEFORE INSERT ON audit WHEN NEW.action = 'finished' BEGIN SELECT RAISE(ABORT, 'mock failure'); END;").unwrap();
    drop(connection);
    let worker = MockWorker::start(path.clone(), catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    assert_eq!(
        worker.client().read(context(), request(lease)).await,
        Err(WorkerError::OutcomeUnknown)
    );
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        1
    );
    let worker = MockWorker::start(path, catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    assert!(
        worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_some()
    );
    worker.shutdown().await.unwrap();
}
