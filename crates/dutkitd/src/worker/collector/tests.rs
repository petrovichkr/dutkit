use super::*;
use crate::{
    auth::{Credential, CredentialAuthority},
    worker::{MockDevice, MockLogSource, dispatch::validate_devices},
};
use dutkit_core::{config::Config, policy::Role, resources::DeviceCatalog};
use dutkit_hardware::MockFault;
use dutkit_protocol::{AcquireRequest, ReadLogsRequest, TtlSeconds};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}

#[derive(Clone, Default)]
struct TestClock {
    seconds: Arc<AtomicU64>,
    panic: Arc<AtomicBool>,
}
impl Clock for TestClock {
    fn elapsed(&self) -> Duration {
        assert!(!self.panic.load(Ordering::SeqCst), "synthetic clock panic");
        Duration::from_secs(self.seconds.load(Ordering::SeqCst))
    }
}

struct Harness {
    state: State<TestClock>,
    authority: CredentialAuthority,
    credential: Credential,
    clock: TestClock,
    _dir: tempfile::TempDir,
}
impl Harness {
    fn new() -> Self {
        Self::new_with_journal_fault(false)
    }
    fn new_with_journal_fault(fault: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let catalog = DeviceCatalog::from_config(
            &Config::parse(include_str!("../../../../../config/lab.example.toml")).unwrap(),
        );
        if fault {
            let path = dir.path().join("db");
            let fault_catalog = DeviceCatalog::from_config(
                &Config::parse(include_str!("../../../../../config/lab.example.toml")).unwrap(),
            );
            drop(dutkit_core::storage::SafetyJournal::open(&path, fault_catalog).unwrap());
            let db = rusqlite::Connection::open(path).unwrap();
            db.execute_batch("CREATE TRIGGER reject_expiry BEFORE INSERT ON lease_audit WHEN NEW.action = 'expired' BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;").unwrap();
        }
        let devices = vec![
            MockDevice::new(id("bench-uart-01"), "uart".into(), vec![])
                .with_log_source(Some(MockLogSource::MockUartTicksV1)),
        ];
        let entries = validate_devices(&catalog, devices).unwrap();
        let clock = TestClock::default();
        let state = State::open(dir.path().join("db"), catalog, clock.clone(), entries, 8).unwrap();
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id("alice"), Role::Tester).unwrap();
        Self {
            state,
            authority,
            credential,
            clock,
            _dir: dir,
        }
    }
    fn acquire(&mut self) -> Id {
        let auth = self.authority.authenticator();
        let ticket = auth.ticket(&self.credential, id("acquire")).unwrap();
        auth.dispatch(&ticket, |ctx| {
            self.state.acquire_logs(
                ctx,
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: TtlSeconds::try_from(15).unwrap(),
                },
                Authority::Authenticated(ticket.clone()),
            )
        })
        .unwrap()
        .unwrap()
        .lease_id
    }
    fn tick(&mut self) {
        let now = self
            .state
            .next_collection_deadline()
            .unwrap_or_else(Instant::now);
        self.state
            .collect_due(Some(&self.authority.authenticator()), now);
    }
    fn attempts(&self) -> u64 {
        self.state.entries["bench-uart-01"].collection_attempts
    }
    fn logs(
        &mut self,
        lease: &Id,
        cursor: Option<Id>,
    ) -> Result<dutkit_protocol::ReadLogsOutput, WorkerError> {
        let auth = self.authority.authenticator();
        let ticket = auth.ticket(&self.credential, id("logs")).unwrap();
        auth.dispatch(&ticket, |ctx| {
            self.state.read_logs(
                ctx,
                ReadLogsRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease.clone(),
                    cursor,
                    limit_bytes: ReadLimit::try_from(8192).unwrap(),
                },
            )
        })
        .unwrap()
    }
    fn release(&mut self, lease: &Id) {
        let auth = self.authority.authenticator();
        let ticket = auth.ticket(&self.credential, id("release")).unwrap();
        auth.dispatch(&ticket, |ctx| self.state.release_logs(ctx, lease))
            .unwrap()
            .unwrap();
    }
}

#[test]
fn manual_ticks_are_bounded_no_catchup_and_renew_keeps_history_and_cursor() {
    let mut h = Harness::new();
    h.state
        .collect_due(Some(&h.authority.authenticator()), Instant::now() + PERIOD);
    assert_eq!(h.attempts(), 0);
    assert!(h.state.next_collection_deadline().is_none());
    let lease = h.acquire();
    assert_eq!(h.logs(&lease, None).unwrap().data_base64, "");
    let future = h.state.next_collection_deadline().unwrap() + Duration::from_secs(1000);
    h.state
        .collect_due(Some(&h.authority.authenticator()), future);
    assert_eq!(h.attempts(), 1);
    // Same wall-clock deadline cannot replay any of the missed 10,000 ticks.
    h.state
        .collect_due(Some(&h.authority.authenticator()), future);
    assert_eq!(h.attempts(), 1);
    let first = h.logs(&lease, None).unwrap();
    assert_eq!(first.data_base64, "AP9UCg==");
    let auth = h.authority.authenticator();
    let ticket = auth.ticket(&h.credential, id("renew")).unwrap();
    auth.dispatch(&ticket, |ctx| {
        h.state
            .core
            .renew(ctx, &lease, TtlSeconds::try_from(30).unwrap())
    })
    .unwrap()
    .unwrap();
    assert_eq!(h.logs(&lease, None).unwrap(), first);
    h.tick();
    assert_eq!(
        h.logs(&lease, Some(first.next_cursor)).unwrap().data_base64,
        "AP9UCg=="
    );
    assert_eq!(h.state.attempts(&id("bench-uart-01")).unwrap(), 0);
}

#[test]
fn revoke_and_role_generation_discard_retention_and_never_resume_on_renew() {
    for revoke in [true, false] {
        let mut h = Harness::new();
        let lease = h.acquire();
        h.tick();
        if revoke {
            h.authority.revoke(&h.credential).unwrap();
        } else {
            h.authority
                .change_role(&h.credential, Role::Tester)
                .unwrap();
        }
        h.tick();
        assert_eq!(h.attempts(), 1);
        assert!(h.state.entries["bench-uart-01"].history.is_none());
        assert!(h.state.next_collection_deadline().is_none());
        if revoke {
            h.credential = h.authority.issue(id("alice"), Role::Tester).unwrap();
        }
        let auth = h.authority.authenticator();
        let ticket = auth.ticket(&h.credential, id("renew")).unwrap();
        auth.dispatch(&ticket, |ctx| {
            h.state
                .core
                .renew(ctx, &lease, TtlSeconds::try_from(30).unwrap())
        })
        .unwrap()
        .unwrap();
        h.tick();
        assert_eq!(h.attempts(), 1);
        assert!(h.logs(&lease, None).is_err());
        h.release(&lease);
        let successor = h.acquire();
        assert_eq!(h.logs(&successor, None).unwrap().data_base64, "");
        h.tick();
        assert_eq!(h.attempts(), 2);
    }
}

#[test]
fn release_exact_expiry_offline_drift_and_fault_stop_before_another_append() {
    for failure in 0..6 {
        let mut h = Harness::new();
        let lease = h.acquire();
        h.tick();
        match failure {
            0 => h.release(&lease),
            1 => h.clock.seconds.store(15, Ordering::SeqCst),
            2 => h
                .state
                .set_fault(&id("bench-uart-01"), Some(MockFault::Offline))
                .unwrap(),
            3 => h
                .state
                .entries
                .get_mut("bench-uart-01")
                .unwrap()
                .adapter
                .as_mut()
                .unwrap()
                .set_identity("replacement"),
            4 => h
                .state
                .set_fault(&id("bench-uart-01"), Some(MockFault::OutcomeUnknown))
                .unwrap(),
            _ => h
                .state
                .set_identity(&id("bench-uart-01"), "replacement".into())
                .unwrap(),
        }
        h.tick();
        assert_eq!(h.attempts(), 1, "failure {failure}");
        assert!(h.state.entries["bench-uart-01"].history.is_none());
        assert!(h.state.next_collection_deadline().is_none());
        if failure >= 2 {
            h.state.set_fault(&id("bench-uart-01"), None).unwrap();
            h.state
                .set_identity(&id("bench-uart-01"), "uart".into())
                .unwrap();
            h.tick();
            assert_eq!(h.attempts(), 1);
            assert!(h.state.next_collection_deadline().is_none());
        }
    }
}

#[test]
fn multiple_due_sources_append_only_one_per_turn_and_local_context_is_explicit() {
    let dir = tempfile::tempdir().unwrap();
    let text = include_str!("../../../../../config/lab.example.toml");
    let second = text
        .split("[[devices]]")
        .nth(1)
        .unwrap()
        .replace("bench-uart-01", "bench-uart-02")
        .replace("bench-board-01", "bench-board-02")
        .replace("REPLACE_WITH_APPROVED_ID", "SECOND_SYNTHETIC_ID");
    let catalog = DeviceCatalog::from_config(
        &Config::parse(&format!("{text}\n[[devices]]{second}")).unwrap(),
    );
    let devices = ["bench-uart-01", "bench-uart-02"]
        .into_iter()
        .map(|name| {
            MockDevice::new(id(name), "uart".into(), vec![])
                .with_log_source(Some(MockLogSource::MockUartTicksV1))
        })
        .collect();
    let entries = validate_devices(&catalog, devices).unwrap();
    let mut state = State::open(
        dir.path().join("db"),
        catalog,
        TestClock::default(),
        entries,
        1,
    )
    .unwrap();
    let context = Arc::new(AccessContext::new(id("local"), Role::Tester, id("acquire")));
    for name in ["bench-uart-01", "bench-uart-02"] {
        state
            .acquire_logs(
                &context,
                AcquireRequest {
                    device_id: id(name),
                    ttl_seconds: Default::default(),
                },
                Authority::TrustedLocal(context.clone()),
            )
            .unwrap();
    }
    let due = Instant::now() + PERIOD * 2;
    for expected in [1, 2, 2] {
        state.collect_due(None, due);
        assert_eq!(
            state
                .entries
                .values()
                .map(|e| e.collection_attempts)
                .sum::<u64>(),
            expected
        );
    }
}

#[test]
fn successor_never_inherits_history_or_cursor_and_retention_is_bounded() {
    let mut h = Harness::new();
    let lease = h.acquire();
    h.tick();
    let old = h.logs(&lease, None).unwrap();
    h.release(&lease);
    let successor = h.acquire();
    assert!(h.logs(&successor, Some(old.next_cursor)).is_err());
    assert_eq!(h.logs(&successor, None).unwrap().data_base64, "");
    for _ in 0..2050 {
        h.tick();
    }
    let output = h.logs(&successor, None).unwrap();
    assert!(output.truncated);
    assert_eq!(output.data_base64.len(), 8192_usize.div_ceil(3) * 4);
    h.state.stop_collectors();
    h.tick();
    assert_eq!(h.attempts(), 2051);
}

#[test]
fn backwards_clock_and_journal_failure_never_return_to_healthy_collection() {
    for journal_failure in [false, true] {
        let mut h = Harness::new_with_journal_fault(journal_failure);
        h.acquire();
        h.clock.seconds.store(1, Ordering::SeqCst);
        h.tick();
        if journal_failure {
            h.clock.seconds.store(15, Ordering::SeqCst);
        } else {
            h.clock.seconds.store(0, Ordering::SeqCst);
        }
        h.tick();
        assert_eq!(h.attempts(), 1);
        assert!(h.state.next_collection_deadline().is_none());
        h.clock.seconds.store(2, Ordering::SeqCst);
        assert!(h.state.core.active_log_leases().is_err());
    }
}

#[test]
fn panic_in_timer_dispatch_poison_auth_and_does_not_append() {
    let mut h = Harness::new();
    h.acquire();
    h.tick();
    h.clock.panic.store(true, Ordering::SeqCst);
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h.tick())).is_err());
    h.clock.panic.store(false, Ordering::SeqCst);
    assert_eq!(h.attempts(), 1);
    assert!(h.authority.authenticator().validate(&h.credential).is_err());
    assert!(h.state.next_collection_deadline().is_none());
}

#[test]
fn persistent_uncertainty_denies_collection_even_after_adapter_fault_is_cleared() {
    let mut h = Harness::new();
    let lease = h.acquire();
    h.tick();
    h.state
        .set_fault(&id("bench-uart-01"), Some(MockFault::OutcomeUnknown))
        .unwrap();
    let auth = h.authority.authenticator();
    let ticket = auth.ticket(&h.credential, id("read")).unwrap();
    let result = auth
        .dispatch(&ticket, |ctx| {
            h.state.read(
                ctx,
                crate::worker::FixtureReadRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease,
                    limit: ReadLimit::try_from(1).unwrap(),
                },
            )
        })
        .unwrap();
    assert!(result.is_err());
    h.state.set_fault(&id("bench-uart-01"), None).unwrap();
    assert!(
        h.state
            .core
            .blocked_group("bench-board-01")
            .unwrap()
            .is_some()
    );
    h.tick();
    assert_eq!(h.attempts(), 1);
    assert!(h.state.entries["bench-uart-01"].history.is_none());
    assert!(h.state.next_collection_deadline().is_none());
}

#[tokio::test]
async fn shutdown_drains_admitted_authenticated_logs_without_erasing_history_or_adding_ticks() {
    use crate::worker::{
        Command, FixtureReadRequest, MockWorker,
        authenticated::AuthCommand,
        dispatch::{Stage, TestHook},
    };
    use dutkit_core::clock::ManualClock;
    tokio::time::timeout(Duration::from_secs(5), async {
        let dir = tempfile::tempdir().unwrap();
        let catalog = DeviceCatalog::from_config(
            &Config::parse(include_str!("../../../../../config/lab.example.toml")).unwrap(),
        );
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id("alice"), Role::Tester).unwrap();
        let auth = authority.authenticator();
        let worker = MockWorker::start_authenticated(
            dir.path().join("db"),
            catalog,
            ManualClock::default(),
            vec![
                MockDevice::new(id("bench-uart-01"), "uart".into(), vec![])
                    .with_log_source(Some(MockLogSource::MockUartTicksV1)),
            ],
            8,
            auth.clone(),
        )
        .await
        .unwrap();
        let client = worker.authenticated_client(credential.clone()).unwrap();
        let lease = client
            .acquire(
                id("acquire"),
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: Default::default(),
                },
            )
            .await
            .unwrap()
            .lease_id;
        let request = ReadLogsRequest {
            device_id: id("bench-uart-01"),
            lease_id: lease.clone(),
            cursor: None,
            limit_bytes: Default::default(),
        };
        let context = || AccessContext::new(id("alice"), Role::Tester, id("local"));
        worker
            .control()
            .feed_logs(context(), request.clone(), b"abc".to_vec())
            .await
            .unwrap();
        let (entered, receive) = tokio::sync::oneshot::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        worker
            .control()
            .install_hook(TestHook::Pause {
                stage: Stage::Queued,
                entered,
                resume: wait,
            })
            .await
            .unwrap();
        let pending = worker
            .client()
            .submit_read(
                context(),
                FixtureReadRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease,
                    limit: Default::default(),
                },
            )
            .unwrap();
        receive.await.unwrap(); // worker is now unable to service any timers
        let before = worker
            .endpoint
            .submit(|reply| Command::CollectionAttempts(id("bench-uart-01"), reply))
            .unwrap();
        let ticket = auth
            .ticket(&credential, id("already-admitted-logs"))
            .unwrap();
        let logs = worker
            .endpoint
            .submit(|reply| {
                Command::Authenticated(AuthCommand::Logs(ticket.clone(), request.clone(), reply))
            })
            .unwrap();
        let repeated_logs = worker
            .endpoint
            .submit(|reply| Command::Authenticated(AuthCommand::Logs(ticket, request, reply)))
            .unwrap();
        let after = worker
            .endpoint
            .submit(|reply| Command::CollectionAttempts(id("bench-uart-01"), reply))
            .unwrap();
        worker.endpoint.stop();
        assert_eq!(
            worker.client().list_devices(context(), None).await,
            Err(WorkerError::Closed)
        );
        resume.send(()).unwrap();
        pending.receive().await.unwrap();
        let output = logs
            .await
            .unwrap()
            .expect("admitted live-lease logs must drain after stop");
        assert_eq!(output, repeated_logs.await.unwrap().unwrap());
        let ticks = before.await.unwrap().unwrap();
        assert_eq!(ticks, after.await.unwrap().unwrap());
        // All ticks plus the explicit abc feed remain; the 5 s bound prevents
        // ring overwrite. Do not assume the timer could not precede the feed.
        assert_eq!(
            output.data_base64.len(),
            (3 + 4 * ticks as usize).div_ceil(3) * 4
        );
        let report = worker.shutdown().await.unwrap();
        assert_eq!(report.read_attempts["bench-uart-01"], 1); // only the explicit blocking fixture job
        assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
    })
    .await
    .unwrap();
}
