use super::*;
use dispatch::{Stage, TestHook};
use dutkit_core::{config::Config, policy::Role};
use dutkit_protocol::ReadLimit;
use std::{sync::atomic::AtomicU64, time::Duration};

fn exchange_request(lease_id: Id) -> dutkit_protocol::TestExchangeRequest {
    dutkit_protocol::TestExchangeRequest {
        device_id: id("bench-uart-01"),
        lease_id,
        test_profile_id: id("mock-loopback-v1"),
        timeout_ms: Default::default(),
        idempotency_key: id("fixed-key"),
    }
}
fn exchange_fixtures() -> Vec<MockDevice> {
    vec![
        MockDevice::new(id("bench-uart-01"), "mock-uart".into(), vec![])
            .with_test_profiles(vec![id("mock-loopback-v1")]),
    ]
}

#[tokio::test(flavor = "current_thread")]
async fn exchange_duplicate_key_still_resolves_with_full_capacity_one_pending_queue() {
    use crate::auth::CredentialAuthority;
    use std::{future::Future, task::Poll};
    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path,
        catalog(),
        TestClock::default(),
        exchange_fixtures(),
        1,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential).unwrap();
    let lease = lease(&worker).await;
    let request = exchange_request(lease);
    let (hook, entered, resume) = pause(Stage::ExchangeQueued);
    worker.control().install_hook(hook).await.unwrap();
    let first = client
        .test_exchange(id("first"), request.clone())
        .await
        .unwrap();
    entered.await.unwrap();
    let second = client.test_exchange(id("second"), request);
    tokio::pin!(second);
    std::future::poll_fn(|cx| match second.as_mut().poll(cx) {
        Poll::Pending => Poll::Ready(()),
        Poll::Ready(_) => panic!("paused worker must not finish second submit"),
    })
    .await;
    resume.send(()).unwrap();
    assert_eq!(second.await.unwrap().id, first.id);
    assert_eq!(
        worker.shutdown().await.unwrap().exchange_attempts["bench-uart-01"],
        1
    );
}

#[tokio::test(flavor = "current_thread")]
async fn exchange_expiry_after_durable_start_settles_without_io_or_worker_loss() {
    use crate::auth::CredentialAuthority;
    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let clock = TestClock::default();
    let worker = MockWorker::start_authenticated(
        path.clone(),
        catalog(),
        clock.clone(),
        exchange_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential).unwrap();
    let lease = lease(&worker).await;
    let (hook, entered, resume) = pause(Stage::ExchangeStarted);
    worker.control().install_hook(hook).await.unwrap();
    let job = client
        .test_exchange(id("submit"), exchange_request(lease))
        .await
        .unwrap();
    entered.await.unwrap();
    clock.0.store(15, Ordering::SeqCst);
    resume.send(()).unwrap();
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
    let db = rusqlite::Connection::open(path).unwrap();
    let state: String = db
        .query_row(
            "SELECT state FROM jobs WHERE id=?1",
            [job.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(state, "failed");
}

#[tokio::test(flavor = "current_thread")]
async fn exchange_crash_after_io_keeps_unknown_key_and_group_block_without_replay() {
    use crate::auth::CredentialAuthority;
    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path.clone(),
        catalog(),
        TestClock::default(),
        exchange_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential.clone()).unwrap();
    let lease = lease(&worker).await;
    let request = exchange_request(lease);
    let (entered, receive) = oneshot::channel();
    worker
        .control()
        .install_hook(TestHook::Crash {
            stage: Stage::ExchangePerformed,
            entered,
        })
        .await
        .unwrap();
    let job = client
        .test_exchange(id("submit"), request.clone())
        .await
        .unwrap();
    assert_eq!(receive.await.unwrap(), 1);
    assert_eq!(worker.shutdown().await, Err(WorkerError::OutcomeUnknown));
    // The panic poisons the old in-process auth lock as intended. A genuine
    // daemon restart constructs a new authority from its protected store.
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path,
        catalog(),
        TestClock::default(),
        exchange_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential).unwrap();
    let replay = client
        .test_exchange(id("recover-key"), request)
        .await
        .unwrap();
    assert_eq!(replay.id, job.id);
    assert_eq!(replay.state, dutkit_core::storage::JobState::OutcomeUnknown);
    assert!(
        worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        worker.shutdown().await.unwrap().exchange_attempts["bench-uart-01"],
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn exchange_queued_execution_revalidates_auth_ttl_identity_and_cancellation() {
    use crate::auth::CredentialAuthority;
    for scenario in 0..5 {
        let (_dir, path) = database();
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id("alice"), Role::Tester).unwrap();
        let clock = TestClock::default();
        let worker = MockWorker::start_authenticated(
            path.clone(),
            catalog(),
            clock.clone(),
            exchange_fixtures(),
            8,
            authority.authenticator(),
        )
        .await
        .unwrap();
        let client = worker.authenticated_client(credential.clone()).unwrap();
        let lease = lease(&worker).await;
        let (hook, entered, resume) = pause(Stage::ExchangeQueued);
        worker.control().install_hook(hook).await.unwrap();
        let job = client
            .test_exchange(id("submit"), exchange_request(lease.clone()))
            .await
            .unwrap();
        assert_eq!(job.state, dutkit_core::storage::JobState::Queued);
        entered.await.unwrap();
        let waiting = match scenario {
            0 => {
                authority.revoke(&credential).unwrap();
                None
            }
            1 => {
                authority.change_role(&credential, Role::Observer).unwrap();
                None
            }
            2 => {
                clock.0.store(15, Ordering::SeqCst);
                None
            }
            3 => Some(
                worker
                    .endpoint
                    .submit(|reply| Command::Cancel(context(), job.id.clone(), reply))
                    .unwrap(),
            ),
            _ => Some(
                worker
                    .endpoint
                    .submit(|reply| {
                        Command::Identity(id("bench-uart-01"), "new-uart".into(), reply)
                    })
                    .unwrap(),
            ),
        };
        resume.send(()).unwrap();
        if let Some(waiting) = waiting {
            waiting.await.unwrap().unwrap();
        }
        let report = worker.shutdown().await.unwrap();
        assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
        let db = rusqlite::Connection::open(path).unwrap();
        let state: String = db
            .query_row(
                "SELECT state FROM jobs WHERE id=?1",
                [job.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            state,
            if scenario == 4 {
                "outcome_unknown"
            } else {
                "canceled"
            },
            "scenario {scenario}"
        );
        let keys: u64 = db
            .query_row("SELECT count(*) FROM exchange_requests", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(keys, 1);
    }
}

#[tokio::test(flavor = "current_thread")]
async fn exchange_fault_classification_and_restart_idempotency_never_replay() {
    use crate::auth::CredentialAuthority;
    for fault in [
        None,
        Some(MockFault::Timeout),
        Some(MockFault::OutcomeUnknown),
    ] {
        let (_dir, path) = database();
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id("alice"), Role::Tester).unwrap();
        let worker = MockWorker::start_authenticated(
            path.clone(),
            catalog(),
            TestClock::default(),
            exchange_fixtures(),
            8,
            authority.authenticator(),
        )
        .await
        .unwrap();
        let client = worker.authenticated_client(credential.clone()).unwrap();
        let lease = lease(&worker).await;
        worker
            .control()
            .set_fault(id("bench-uart-01"), fault)
            .await
            .unwrap();
        let spec = exchange_request(lease);
        let first = client
            .test_exchange(id("submit"), spec.clone())
            .await
            .unwrap();
        let report = worker.shutdown().await.unwrap();
        assert_eq!(report.exchange_attempts["bench-uart-01"], 1);
        let worker = MockWorker::start_authenticated(
            path,
            catalog(),
            TestClock::default(),
            exchange_fixtures(),
            8,
            authority.authenticator(),
        )
        .await
        .unwrap();
        let client = worker.authenticated_client(credential).unwrap();
        let replay = client
            .test_exchange(id("repeat-after-restart"), spec.clone())
            .await
            .unwrap();
        assert_eq!(replay.id, first.id);
        let expected = match fault {
            None => dutkit_core::storage::JobState::Succeeded,
            Some(MockFault::Timeout) => dutkit_core::storage::JobState::Failed,
            _ => dutkit_core::storage::JobState::OutcomeUnknown,
        };
        assert_eq!(replay.state, expected);
        let mut changed = spec;
        changed.timeout_ms = dutkit_protocol::ExchangeTimeout::try_from(101).unwrap();
        assert_eq!(
            client
                .test_exchange(id("changed"), changed)
                .await
                .unwrap_err(),
            WorkerError::Core(JournalError::Domain(ErrorCode::InvalidArgument))
        );
        assert_eq!(
            worker.shutdown().await.unwrap().exchange_attempts["bench-uart-01"],
            0
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn lost_exchange_submit_reply_still_schedules_exactly_once_and_drains() {
    use crate::auth::CredentialAuthority;
    use std::{future::Future, task::Poll};
    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path,
        catalog(),
        TestClock::default(),
        exchange_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential).unwrap();
    let lease = lease(&worker).await;
    let (hook, entered, resume) = pause(Stage::Read);
    worker.control().install_hook(hook).await.unwrap();
    let occupying = worker
        .client()
        .submit_read(context(), request(lease.clone()))
        .unwrap();
    entered.await.unwrap();
    let request = exchange_request(lease);
    {
        let future = client.test_exchange(id("lost-reply"), request.clone());
        tokio::pin!(future);
        std::future::poll_fn(|cx| match future.as_mut().poll(cx) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(_) => panic!("initial submit must suspend before worker reply"),
        })
        .await;
    }
    resume.send(()).unwrap();
    occupying.receive().await.unwrap();
    let replay = client
        .test_exchange(id("explicit-recovery"), request)
        .await
        .unwrap();
    assert!(matches!(
        replay.state,
        dutkit_core::storage::JobState::Queued | dutkit_core::storage::JobState::Succeeded
    ));
    assert_eq!(
        worker.shutdown().await.unwrap().exchange_attempts["bench-uart-01"],
        1
    );
}

fn logs_request(lease_id: Id) -> ReadLogsRequest {
    ReadLogsRequest {
        device_id: id("bench-uart-01"),
        lease_id,
        cursor: None,
        limit_bytes: ReadLimit::default(),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn uncertain_physical_group_blocks_both_log_read_and_local_feed() {
    let (_dir, path) = database();
    let worker = MockWorker::start(path, catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let lease = lease(&worker).await;
    worker
        .control()
        .set_fault(id("bench-uart-01"), Some(MockFault::OutcomeUnknown))
        .await
        .unwrap();
    assert!(
        worker
            .client()
            .read(context(), request(lease.clone()))
            .await
            .is_err()
    );
    worker
        .control()
        .set_fault(id("bench-uart-01"), None)
        .await
        .unwrap();
    assert_eq!(
        worker
            .client()
            .read_logs(context(), logs_request(lease.clone()))
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
    assert_eq!(
        worker
            .control()
            .feed_logs(context(), logs_request(lease), vec![99])
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::OutcomeUnknown))
    );
    worker.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn logs_binary_cursors_overwrite_renew_and_new_lease_privacy_without_hardware_jobs() {
    let (_dir, path) = database();
    let worker = MockWorker::start(
        path.clone(),
        catalog(),
        TestClock::default(),
        vec![MockDevice::new(
            id("bench-uart-01"),
            "mock-uart".into(),
            vec![0, 255, 0xe2, 0x82, 0xac],
        )],
        8,
    )
    .await
    .unwrap();
    let client = worker.client();
    let control = worker.control();
    // Input arriving without a valid lease is rejected and never saved for later.
    assert!(
        control
            .feed_logs(context(), logs_request(id("no-lease")), b"private".to_vec())
            .await
            .is_err()
    );
    assert_eq!(control.attempts(id("bench-uart-01")).await.unwrap(), 0);
    let first = lease(&worker).await;
    let mut request = logs_request(first.clone());
    request.limit_bytes = ReadLimit::try_from(3).unwrap();
    let chunk = client.read_logs(context(), request.clone()).await.unwrap();
    assert_eq!(chunk.data_base64, "AP/i"); // Deliberately split a UTF-8 code point.
    assert!(chunk.untrusted);
    assert!(!format!("{chunk:?}").contains("AP/i"));
    request.cursor = Some(chunk.next_cursor.clone());
    let next = client.read_logs(context(), request.clone()).await.unwrap();
    assert_eq!(next.data_base64, "gqw=");
    let mut tail_request = request.clone();
    tail_request.cursor = Some(next.next_cursor.clone());
    let tail = client.read_logs(context(), tail_request).await.unwrap();
    assert!(tail.data_base64.is_empty());
    assert_eq!(tail.next_cursor, next.next_cursor);
    assert_eq!(
        client.read_logs(context(), request.clone()).await.unwrap(),
        next
    ); // Replay is a pure snapshot.
    client
        .renew(context(), first.clone(), TtlSeconds::default())
        .await
        .unwrap();
    assert_eq!(
        client.read_logs(context(), request.clone()).await.unwrap(),
        next
    );
    let future = id(&format!(
        "{}-ffffffffffffffff",
        &chunk.next_cursor.as_str()[..32]
    ));
    request.cursor = Some(future);
    assert_eq!(
        client
            .read_logs(context(), request.clone())
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    request.cursor = Some(chunk.next_cursor.clone());
    control
        .feed_logs(context(), request.clone(), vec![b'x'; 8192])
        .await
        .unwrap();
    assert!(
        control
            .feed_logs(context(), request.clone(), vec![b'y'; 8193])
            .await
            .is_err()
    );
    let overwritten = client.read_logs(context(), request.clone()).await.unwrap();
    assert!(overwritten.truncated);
    assert_eq!(overwritten.data_base64, "eHh4");
    let bob = AccessContext::new(id("bob"), Role::Tester, id("bob-request"));
    assert_eq!(
        control
            .feed_logs(bob, request.clone(), vec![b'z'])
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        client.read_logs(context(), request.clone()).await.unwrap(),
        overwritten
    );
    let bob = AccessContext::new(id("bob"), Role::Tester, id("bob-request"));
    assert_eq!(
        client.read_logs(bob, request.clone()).await.unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::Forbidden))
    );
    client.release(context(), first).await.unwrap();
    let second = lease(&worker).await;
    request.lease_id = second;
    assert_eq!(
        client
            .read_logs(context(), request.clone())
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    request.cursor = None;
    assert_eq!(
        client
            .read_logs(context(), request)
            .await
            .unwrap()
            .data_base64,
        ""
    );
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        0
    );
    let connection = rusqlite::Connection::open(path).unwrap();
    let jobs: u64 = connection
        .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(jobs, 0);
}

#[tokio::test(flavor = "current_thread")]
async fn logs_expiry_identity_restart_and_missing_adapters_fail_closed() {
    let (_dir, path) = database();
    let clock = TestClock::default();
    let worker = MockWorker::start(path.clone(), catalog(), clock.clone(), fixtures(), 8)
        .await
        .unwrap();
    let first = lease(&worker).await;
    let initial = worker
        .client()
        .read_logs(context(), logs_request(first.clone()))
        .await
        .unwrap();
    clock.0.store(15, Ordering::SeqCst);
    assert_eq!(
        worker
            .client()
            .read_logs(context(), logs_request(first.clone()))
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert!(
        worker
            .control()
            .feed_logs(context(), logs_request(first), b"expired".to_vec())
            .await
            .is_err()
    );
    let second = lease(&worker).await;
    assert!(
        worker
            .client()
            .read_logs(context(), logs_request(second.clone()))
            .await
            .unwrap()
            .data_base64
            .is_empty()
    );
    worker
        .control()
        .set_fault(id("bench-uart-01"), Some(MockFault::Offline))
        .await
        .unwrap();
    assert_eq!(
        worker
            .client()
            .read_logs(context(), logs_request(second))
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::IdentityChanged))
    );
    worker.shutdown().await.unwrap();
    let worker = MockWorker::start(path.clone(), catalog(), TestClock::default(), fixtures(), 8)
        .await
        .unwrap();
    let third = lease(&worker).await;
    let mut request = logs_request(third.clone());
    request.cursor = Some(initial.next_cursor);
    assert_eq!(
        worker
            .client()
            .read_logs(context(), request)
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    worker
        .control()
        .set_identity(id("bench-uart-01"), "mock-uart-new".into())
        .await
        .unwrap();
    assert_eq!(
        worker
            .client()
            .read_logs(context(), logs_request(third))
            .await
            .unwrap_err(),
        WorkerError::Core(JournalError::Domain(ErrorCode::IdentityChanged))
    );
    worker.shutdown().await.unwrap();
    let worker = MockWorker::start(path, catalog(), TestClock::default(), vec![], 8)
        .await
        .unwrap();
    assert!(
        worker
            .client()
            .acquire(
                context(),
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: TtlSeconds::default()
                }
            )
            .await
            .is_err()
    );
    worker.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn queued_logs_revalidate_current_auth_and_do_not_create_jobs_or_collect() {
    use crate::auth::CredentialAuthority;
    use std::{future::Future, task::Poll};
    for downgrade in [false, true] {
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
        let client = worker.authenticated_client(credential.clone()).unwrap();
        let (hook, entered, resume) = pause(Stage::Read);
        worker.control().install_hook(hook).await.unwrap();
        let first = worker
            .client()
            .submit_read(context(), request(lease.clone()))
            .unwrap();
        entered.await.unwrap();
        let queued = client.read_logs(id("logs-queued"), logs_request(lease.clone()));
        tokio::pin!(queued);
        std::future::poll_fn(|cx| match queued.as_mut().poll(cx) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(_) => panic!("paused worker must not finish queued logs"),
        })
        .await;
        if downgrade {
            authority.change_role(&credential, Role::Observer).unwrap();
        } else {
            authority.revoke(&credential).unwrap();
        }
        resume.send(()).unwrap();
        first.receive().await.unwrap();
        assert_eq!(
            queued.await.unwrap_err(),
            WorkerError::Core(JournalError::Domain(ErrorCode::Unauthorized))
        );
        if downgrade {
            assert_eq!(
                client
                    .read_logs(id("new-role"), logs_request(lease))
                    .await
                    .unwrap_err(),
                WorkerError::Core(JournalError::Domain(ErrorCode::Forbidden))
            );
        }
        worker.shutdown().await.unwrap();
    }
}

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
        &Config::parse(include_str!("../../../../config/lab.example.toml")).unwrap(),
    )
}
fn fixtures() -> Vec<MockDevice> {
    vec![MockDevice::new(
        id("bench-uart-01"),
        "mock-uart".into(),
        vec![0, 255, 1],
    )]
}

fn stand_catalog() -> DeviceCatalog {
    let config = include_str!("../../../../config/lab.example.toml")
        .replace("schema_version = 1", "schema_version = 2")
        .replace(
            "\"read_logs\", \"approved_test_exchange\"",
            "\"read_logs\", \"approved_test_exchange\", \"uart_stream\"",
        );
    DeviceCatalog::from_config(
        &Config::parse(&format!(
            "{config}\n\
             [[stands]]\n\
             id = \"main\"\n\
             physical_resource_groups = [\"bench-board-01\", \"bench-usb-01\"]\n\
             uart_stream_principals = [\"alice\", \"bob\"]\n"
        ))
        .unwrap(),
    )
}

fn stand_fixtures() -> Vec<MockDevice> {
    let mut fixtures = fixtures();
    fixtures.extend([
        MockDevice::new(id("bench-probe-01"), "mock-probe".into(), vec![]),
        MockDevice::new(id("bench-usb-01"), "mock-usb".into(), vec![]),
    ]);
    fixtures
}

#[tokio::test]
async fn uart_timer_checks_current_deadline_and_revokes_without_traffic() {
    use crate::auth::CredentialAuthority;
    use dutkit_core::storage::StandLeaseState;

    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let alice = authority.issue(id("alice"), Role::Tester).unwrap();
    let bob = authority.issue(id("bob"), Role::Tester).unwrap();
    let clock = TestClock::default();
    let worker = MockWorker::start_authenticated(
        path,
        stand_catalog(),
        clock.clone(),
        stand_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let alice = worker.authenticated_client(alice).unwrap();
    let bob = worker.authenticated_client(bob).unwrap();
    let lease = alice
        .stand_acquire(id("acquire"), id("main"), TtlSeconds::default())
        .await
        .unwrap()
        .lease_id;
    let channel = alice
        .open_uart(id("open"), lease.clone(), id("bench-uart-01"))
        .await
        .unwrap();
    assert_eq!(channel.start().await.unwrap(), b"mock-uart-ready\r\n");

    clock.0.store(59, Ordering::SeqCst);
    alice
        .stand_renew(
            id("renew"),
            lease.clone(),
            TtlSeconds::try_from(15).unwrap(),
        )
        .await
        .unwrap();
    clock.0.store(60, Ordering::SeqCst);
    assert_eq!(channel.write(vec![1]).await.unwrap(), vec![1]);
    clock.0.store(74, Ordering::SeqCst);
    tokio::time::timeout(Duration::from_secs(2), channel.closed())
        .await
        .unwrap();
    assert!(channel.write(vec![2]).await.is_err());
    assert_eq!(
        alice.stand_get(id("get"), lease).await.unwrap().state,
        StandLeaseState::Expired,
    );
    bob.stand_acquire(id("successor"), id("main"), TtlSeconds::default())
        .await
        .unwrap();
    worker.shutdown().await.unwrap();
}

#[tokio::test]
async fn uart_unconfirmed_member_stop_blocks_all_groups_after_restart() {
    use crate::auth::CredentialAuthority;
    use dutkit_core::storage::StandLeaseState;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runtime.sqlite");
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path.clone(),
        stand_catalog(),
        TestClock::default(),
        stand_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let alice = worker.authenticated_client(credential.clone()).unwrap();
    let lease = alice
        .stand_acquire(id("acquire"), id("main"), TtlSeconds::default())
        .await
        .unwrap()
        .lease_id;
    let channel = alice
        .open_uart(id("open"), lease.clone(), id("bench-uart-01"))
        .await
        .unwrap();
    worker
        .control()
        .set_fault(id("bench-usb-01"), Some(MockFault::OutcomeUnknown))
        .await
        .unwrap();
    assert_eq!(
        alice.stand_release(id("release"), lease.clone()).await,
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown).into()),
    );
    tokio::time::timeout(Duration::from_secs(2), channel.closed())
        .await
        .unwrap();
    worker.shutdown().await.unwrap();

    let restarted = MockWorker::start_authenticated(
        path,
        stand_catalog(),
        TestClock::default(),
        stand_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let alice = restarted.authenticated_client(credential).unwrap();
    assert_eq!(
        alice
            .stand_get(id("check"), lease.clone())
            .await
            .unwrap()
            .state,
        StandLeaseState::RecoveryRequired,
    );
    assert_eq!(
        alice
            .stand_acquire(id("retry"), id("main"), TtlSeconds::default())
            .await,
        Err(JournalError::Domain(ErrorCode::OutcomeUnknown).into()),
    );
    #[cfg(target_os = "linux")]
    {
        use crate::operator_socket::OperatorSocket;
        use serde_json::{Value, json};
        use std::{fs, os::unix::fs::PermissionsExt};
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::UnixStream,
        };

        async fn request(socket: &mut BufReader<UnixStream>, request: Value) -> Value {
            socket
                .get_mut()
                .write_all(format!("{request}\n").as_bytes())
                .await
                .unwrap();
            let mut response = String::new();
            tokio::time::timeout(Duration::from_secs(5), socket.read_line(&mut response))
                .await
                .unwrap()
                .unwrap();
            serde_json::from_str(&response).unwrap()
        }

        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let policy = dir.path().join("operators.json");
        fs::write(
            &policy,
            json!({"schema_version":1,"operator_uids":[rustix::process::geteuid().as_raw()]})
                .to_string(),
        )
        .unwrap();
        fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
        let control = restarted.control();
        let server = OperatorSocket::bind(dir.path(), &policy, control.clone())
            .await
            .unwrap();
        let (stop, wait) = oneshot::channel();
        let task = tokio::spawn(server.run(async {
            let _ = wait.await;
        }));
        let mut operator = BufReader::new(
            UnixStream::connect(dir.path().join("operator.sock"))
                .await
                .unwrap(),
        );
        let prepare = json!({"command":"prepare_stand","stand_id":"main"});
        let confirm = |plan: Value| {
            assert_eq!(plan["ok"], true);
            json!({"command":"confirm","plan_id":plan["data"]["plan_id"],"confirmation":plan["data"]["confirmation"]})
        };
        let approved = confirm(request(&mut operator, prepare.clone()).await);
        control
            .set_fault(id("bench-usb-01"), Some(MockFault::OutcomeUnknown))
            .await
            .unwrap();
        assert_eq!(
            request(&mut operator, approved.clone()).await["error"]["code"],
            "OUTCOME_UNKNOWN"
        );
        assert_eq!(
            alice
                .stand_get(id("check-faulted"), lease.clone())
                .await
                .unwrap()
                .state,
            StandLeaseState::RecoveryRequired
        );
        control.set_fault(id("bench-usb-01"), None).await.unwrap();
        assert_eq!(
            request(&mut operator, approved).await["error"]["code"],
            "APPROVAL_REQUIRED"
        );
        let approved = confirm(request(&mut operator, prepare).await);
        assert_eq!(request(&mut operator, approved).await["ok"], true);
        assert_eq!(
            alice
                .stand_get(id("check-recovered"), lease)
                .await
                .unwrap()
                .state,
            StandLeaseState::Restarted
        );
        stop.send(()).unwrap();
        task.await.unwrap().unwrap();
    }
    restarted.shutdown().await.unwrap();
}

#[tokio::test]
async fn uart_admission_serializes_with_release_in_both_orders() {
    use crate::auth::CredentialAuthority;
    use dutkit_core::storage::StandLeaseState;

    let (_dir, path) = database();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path,
        stand_catalog(),
        TestClock::default(),
        stand_fixtures(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let alice = worker.authenticated_client(credential).unwrap();
    let acquire = || alice.stand_acquire(id("acquire"), id("main"), TtlSeconds::default());
    let lease = acquire().await.unwrap().lease_id;
    let (open, release) = tokio::join!(
        biased;
        alice.open_uart(id("open-first"), lease.clone(), id("bench-uart-01")),
        alice.stand_release(id("release-second"), lease.clone()),
    );
    let channel = open.unwrap();
    assert_eq!(release.unwrap().state, StandLeaseState::Released);
    assert!(channel.start().await.is_err());
    channel.closed().await;

    let lease = acquire().await.unwrap().lease_id;
    let (release, open) = tokio::join!(
        biased;
        alice.stand_release(id("release-first"), lease.clone()),
        alice.open_uart(id("open-second"), lease, id("bench-uart-01")),
    );
    assert_eq!(release.unwrap().state, StandLeaseState::Released);
    assert!(matches!(
        open,
        Err(WorkerError::Core(JournalError::Domain(
            ErrorCode::LeaseExpired
        )))
    ));
    acquire().await.unwrap();
    worker.shutdown().await.unwrap();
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
    let second = client.submit_read(id("second"), request(lease)).unwrap();
    resume.send(()).unwrap();
    first.receive().await.unwrap();
    second.receive().await.unwrap();
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        2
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
