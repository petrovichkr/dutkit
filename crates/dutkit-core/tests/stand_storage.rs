use dutkit_core::{
    clock::Clock,
    config::Config,
    gateway::{AccessContext, ExchangeSpec, GatewayCore},
    policy::Role,
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
    storage::{
        BlockReason, Completion, JobState, JournalContext, JournalError, SafetyJournal,
        StandLeaseState,
    },
};
use dutkit_protocol::{AcquireRequest, Capability, ErrorCode, Id, ReadLimit, TtlSeconds};
use rusqlite::Connection;
use std::{
    fs,
    path::Path,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

const LEGACY_CONFIG: &str = include_str!("../../../config/lab.example.toml");
const STANDS: &str = r#"
[[stands]]
id = "main"
physical_resource_groups = ["bench-board-01", "analyzer"]

[[stands]]
id = "spare"
physical_resource_groups = ["bench-usb-01"]
"#;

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

fn ttl(seconds: u64) -> TtlSeconds {
    TtlSeconds::try_from(seconds).unwrap()
}

fn context(principal: &str, role: Role) -> AccessContext {
    AccessContext::new(id(principal), role, id(&format!("request-{principal}")))
}

fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(&Config::parse(LEGACY_CONFIG).unwrap())
}

fn stand_catalog(stands: &str) -> DeviceCatalog {
    stand_catalog_from(LEGACY_CONFIG, stands)
}

fn stand_catalog_from(legacy: &str, stands: &str) -> DeviceCatalog {
    // Keep an extra interface in the board's group as well as an extra group.
    let usb = &LEGACY_CONFIG[LEGACY_CONFIG.rfind("[[devices]]").unwrap()..];
    let analyzer = usb
        .replace("bench-usb-01", "analyzer")
        .replace("REPLACE_WITH_APPROVED_SERIAL", "analyzer-serial");
    let config = legacy.replace("schema_version = 1", "schema_version = 2");
    DeviceCatalog::from_config(&Config::parse(&format!("{config}{analyzer}{stands}")).unwrap())
}

fn ready(identity: &str) -> ObservationState {
    ObservationState::Ready {
        identity: DeviceIdentity::try_from(identity.to_owned()).unwrap(),
    }
}

fn open(path: &Path, clock: TestClock) -> GatewayCore<TestClock> {
    let devices = stand_catalog(STANDS);
    let mut core = GatewayCore::open_stand(path, stand_catalog(STANDS), clock).unwrap();
    for device in devices.devices() {
        let name = device.id().as_str();
        core.observe(name, ready(name)).unwrap();
    }
    core
}

fn channel_catalog() -> DeviceCatalog {
    let split = LEGACY_CONFIG.find("[[devices]]").unwrap();
    let (_, devices) = LEGACY_CONFIG.split_at(split);
    let (_, uart) = devices.split_once("[[devices]]").unwrap();
    let uart = uart.split("[[devices]]").next().unwrap();
    let config = format!(
        "{}\n[[devices]]{}",
        LEGACY_CONFIG,
        uart.replace("bench-uart-01", "analyzer-uart")
            .replace("bench-board-01", "analyzer")
            .replace("REPLACE_WITH_APPROVED_ID", "ANALYZER_UART"),
    )
    .replace("schema_version = 1", "schema_version = 2")
    .replace(
        r#""read_logs", "approved_test_exchange""#,
        r#""read_logs", "approved_test_exchange", "uart_stream""#,
    );
    let stands = STANDS.replace(
        r#"id = "main""#,
        "id = \"main\"\nuart_stream_principals = [\"alice\", \"bob\"]",
    );
    DeviceCatalog::from_config(&Config::parse(&format!("{config}{stands}")).unwrap())
}

fn open_channels(path: &Path, clock: TestClock) -> GatewayCore<TestClock> {
    let catalog = channel_catalog();
    let mut core = GatewayCore::open_stand(path, channel_catalog(), clock).unwrap();
    for device in catalog.devices() {
        let name = device.id().as_str();
        core.observe(name, ready(name)).unwrap();
    }
    core
}

#[test]
fn release_waits_for_stop_on_both_open_and_opening_interfaces() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = open_channels(&dir.path().join("stand.sqlite"), TestClock::default());
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let observer = context("alice", Role::Observer);
    let main = id("main");
    let uart = id("bench-uart-01");
    let analyzer = id("analyzer-uart");
    let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap().lease_id;
    assert_eq!(
        core.stand_channel_opening(&bob, &lease, &uart),
        Err(ErrorCode::Forbidden.into())
    );
    assert_eq!(
        core.stand_channel_opening(&observer, &lease, &uart),
        Err(ErrorCode::Forbidden.into())
    );
    let open = core.stand_channel_opening(&alice, &lease, &uart).unwrap();
    core.stand_channel_opened(&alice, &open).unwrap();
    assert_eq!(
        core.stand_channel_opening(&alice, &lease, &uart),
        Err(ErrorCode::Busy.into())
    );
    let opening = core
        .stand_channel_opening(&alice, &lease, &analyzer)
        .unwrap();
    assert_eq!(
        core.stand_release(&alice, &lease).unwrap().state,
        StandLeaseState::Revoking
    );
    let revoking = core.stand_release(&observer, &lease).unwrap();
    assert_eq!(revoking.state, StandLeaseState::Revoking);
    assert_eq!(revoking.expires_in, Duration::ZERO);
    assert_eq!(
        core.stand_current(&observer, &main).unwrap(),
        Some(revoking)
    );
    assert!(core.get_device(&bob, &uart).unwrap().leased);
    assert_eq!(
        core.stand_channel_opened(&alice, &opening),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(
        core.stand_channel_authorize(&alice, &open),
        Err(ErrorCode::LeaseExpired.into())
    );
    let due = core.stand_tick().unwrap();
    assert_eq!(due.len(), 2);
    assert!(due.iter().all(|candidate| candidate.stop_required));
    core.stand_channel_confirm_stopped(&open).unwrap();
    assert_eq!(
        core.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::Busy.into())
    );
    assert!(core.stand_acquire(&bob, &id("spare"), ttl(15)).is_ok());
    core.stand_channel_confirm_stopped(&opening).unwrap();
    assert_eq!(
        core.stand_release(&observer, &lease).unwrap().state,
        StandLeaseState::Released
    );
    let successor = core.stand_acquire(&bob, &main, ttl(15)).unwrap().lease_id;
    assert!(core.stand_channel_opening(&bob, &successor, &uart).is_ok());
    assert_eq!(
        core.stand_channel_opening(&alice, &lease, &uart),
        Err(ErrorCode::LeaseExpired.into())
    );
}

#[test]
fn reconnect_and_renew_do_not_accept_stale_channel_work() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let mut core = open_channels(&dir.path().join("stand.sqlite"), clock.clone());
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let main = id("main");
    let uart = id("bench-uart-01");
    let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap().lease_id;
    let old = core.stand_channel_opening(&alice, &lease, &uart).unwrap();
    core.stand_channel_closing(&old).unwrap();
    assert_eq!(
        core.stand_channel_authorize(&alice, &old),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(
        core.stand_channel_opening(&alice, &lease, &uart),
        Err(ErrorCode::Busy.into())
    );
    core.stand_channel_confirm_stopped(&old).unwrap();
    let current = core.stand_channel_opening(&alice, &lease, &uart).unwrap();
    assert_ne!(old, current);
    core.stand_channel_confirm_stopped(&old).unwrap();
    core.stand_channel_revoke(&old).unwrap();
    core.stand_channel_uncertain(&old).unwrap();
    assert_eq!(
        core.stand_channel_authorize(&alice, &old),
        Err(ErrorCode::LeaseExpired.into())
    );
    core.stand_channel_opened(&alice, &current).unwrap();

    clock.0.store(14, Ordering::SeqCst);
    core.stand_renew(&alice, &lease, ttl(15)).unwrap();
    clock.0.store(15, Ordering::SeqCst);
    assert!(!core.stand_tick().unwrap()[0].stop_required);
    core.stand_channel_authorize(&alice, &current).unwrap();
    clock.0.store(29, Ordering::SeqCst);
    assert_eq!(
        core.stand_current(&alice, &main).unwrap().unwrap().state,
        StandLeaseState::Revoking
    );
    assert_eq!(
        core.stand_renew(&alice, &lease, ttl(15)),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(
        core.stand_channel_authorize(&alice, &current),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert!(core.stand_tick().unwrap()[0].stop_required);
    assert_eq!(
        core.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::Busy.into())
    );
    core.stand_channel_confirm_stopped(&current).unwrap();
    assert_eq!(
        core.stand_get(&alice, &lease).unwrap().state,
        StandLeaseState::Expired
    );
    assert!(core.stand_acquire(&bob, &main, ttl(15)).is_ok());
}

#[test]
fn matching_channel_sequences_in_another_journal_do_not_supply_stop_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice", Role::Tester);
    let main = id("main");
    let uart = id("bench-uart-01");
    let mut source = open_channels(&dir.path().join("source.sqlite"), TestClock::default());
    let mut target = open_channels(&dir.path().join("target.sqlite"), TestClock::default());
    let source_lease = source.stand_acquire(&alice, &main, ttl(15)).unwrap();
    let target_lease = target.stand_acquire(&alice, &main, ttl(15)).unwrap();
    assert_eq!(source_lease, target_lease);
    let foreign = source
        .stand_channel_opening(&alice, &source_lease.lease_id, &uart)
        .unwrap();
    let local = target
        .stand_channel_opening(&alice, &target_lease.lease_id, &uart)
        .unwrap();
    assert_ne!(foreign, local);
    target
        .stand_release(&alice, &target_lease.lease_id)
        .unwrap();
    assert_eq!(
        target.stand_channel_confirm_stopped(&foreign),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(
        target
            .stand_get(&alice, &target_lease.lease_id)
            .unwrap()
            .state,
        StandLeaseState::Revoking
    );
    target.stand_channel_confirm_stopped(&local).unwrap();
    assert_eq!(
        target
            .stand_get(&alice, &target_lease.lease_id)
            .unwrap()
            .state,
        StandLeaseState::Released
    );
}

#[test]
fn credential_and_generation_revocation_keep_the_whole_stand_reserved() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = open_channels(&dir.path().join("stand.sqlite"), TestClock::default());
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let main = id("main");
    let uart = id("bench-uart-01");
    for credential_lost in [true, false] {
        let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap();
        let permit = core
            .stand_channel_opening(&alice, &lease.lease_id, &uart)
            .unwrap();
        core.stand_channel_opened(&alice, &permit).unwrap();
        if credential_lost {
            core.stand_channel_revoke(&permit).unwrap();
        } else {
            core.observe("analyzer-uart", ready("replacement")).unwrap();
        }
        assert_eq!(
            core.stand_get(&alice, &lease.lease_id).unwrap().state,
            StandLeaseState::Revoking
        );
        assert_eq!(
            core.stand_acquire(&bob, &main, ttl(15)),
            Err(ErrorCode::Busy.into())
        );
        core.stand_channel_confirm_stopped(&permit).unwrap();
        assert_eq!(
            core.stand_get(&alice, &lease.lease_id).unwrap().state,
            StandLeaseState::Revoked
        );
    }
}

#[test]
fn unknown_stop_and_unconfirmed_restart_block_every_group() {
    for state_at_restart in ["opening", "open", "closing", "revoking", "uncertain"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stand.sqlite");
        let alice = context("alice", Role::Tester);
        let bob = context("bob", Role::Tester);
        let main = id("main");
        let uart = id("bench-uart-01");
        let (lease, permit) = {
            let mut core = open_channels(&path, TestClock::default());
            let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap().lease_id;
            let permit = core.stand_channel_opening(&alice, &lease, &uart).unwrap();
            if state_at_restart == "open" {
                core.stand_channel_opened(&alice, &permit).unwrap();
            }
            if state_at_restart == "revoking" {
                core.stand_release(&alice, &lease).unwrap();
            }
            if state_at_restart == "closing" {
                core.stand_channel_closing(&permit).unwrap();
            }
            if state_at_restart == "uncertain" {
                let other = core
                    .stand_channel_opening(&alice, &lease, &id("analyzer-uart"))
                    .unwrap();
                core.stand_channel_uncertain(&permit).unwrap();
                assert_eq!(
                    core.stand_channel_confirm_stopped(&permit),
                    Err(ErrorCode::OutcomeUnknown.into())
                );
                let due = core.stand_tick().unwrap();
                assert_eq!(due.len(), 1);
                assert_eq!(due[0].permit, other);
                assert!(due[0].stop_required);
                core.stand_channel_confirm_stopped(&other).unwrap();
                assert_eq!(
                    core.stand_release(&alice, &lease).unwrap().state,
                    StandLeaseState::RecoveryRequired
                );
            }
            (lease, permit)
        };
        let mut core = open_channels(&path, TestClock::default());
        assert_eq!(
            core.stand_current(&alice, &main).unwrap().unwrap().state,
            StandLeaseState::RecoveryRequired,
            "{state_at_restart}"
        );
        assert_eq!(
            core.stand_release(&alice, &lease).unwrap().state,
            StandLeaseState::RecoveryRequired
        );
        assert_eq!(
            core.stand_channel_confirm_stopped(&permit),
            Err(ErrorCode::LeaseExpired.into())
        );
        for device in [uart, id("analyzer-uart")] {
            assert!(
                core.get_device(&bob, &device)
                    .unwrap()
                    .reconciliation_required
            );
        }
        assert_eq!(
            core.stand_acquire(&bob, &main, ttl(15)),
            Err(ErrorCode::OutcomeUnknown.into())
        );
        assert!(core.stand_acquire(&bob, &id("spare"), ttl(15)).is_ok());
    }
}

#[test]
fn failed_stop_commit_disables_admission_and_preserves_crash_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let main = id("main");
    drop(open_channels(&path, TestClock::default()));
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_stop BEFORE UPDATE OF state ON stand_channels
             WHEN NEW.state = 'stopped' BEGIN SELECT RAISE(ABORT, 'fixture'); END;",
        )
        .unwrap();
    let mut core = open_channels(&path, TestClock::default());
    let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap().lease_id;
    let permit = core
        .stand_channel_opening(&alice, &lease, &id("bench-uart-01"))
        .unwrap();
    core.stand_release(&alice, &lease).unwrap();
    assert_eq!(
        core.stand_channel_confirm_stopped(&permit),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        core.stand_acquire(&bob, &main, ttl(15)),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        core.stand_channel_authorize(&alice, &permit),
        Err(JournalError::Unavailable)
    );
    drop(core);
    assert!(
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE stand_leases SET state = 'restarted', revoke_target = NULL",
                [],
            )
            .is_err()
    );
    let mut recovered = open_channels(&path, TestClock::default());
    assert_eq!(
        recovered.stand_get(&alice, &lease).unwrap().state,
        StandLeaseState::RecoveryRequired
    );
    assert_eq!(
        recovered.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
}

#[test]
fn revocation_cancels_old_exchange_queue_and_denies_old_log_access() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let mut core = open_channels(&path, TestClock::default());
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let main = id("main");
    let uart = id("bench-uart-01");
    let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap().lease_id;
    let mut spec = ExchangeSpec {
        device_id: uart.clone(),
        lease_id: lease.clone(),
        test_profile_id: id("fixed-profile"),
        timeout_ms: 100,
        idempotency_key: id("fixed-key"),
    };
    let queued = core.queue_exchange(&alice, &spec).unwrap().job;
    assert_eq!(
        core.stand_channel_opening(&alice, &lease, &uart),
        Err(ErrorCode::Busy.into())
    );
    core.start_exchange(&alice, &queued.id).unwrap();
    let other = core
        .stand_channel_opening(&alice, &lease, &id("analyzer-uart"))
        .unwrap();
    let conflicting = ExchangeSpec {
        device_id: other.device_id().clone(),
        idempotency_key: id("never-queued"),
        ..spec.clone()
    };
    assert_eq!(
        core.queue_exchange(&alice, &conflicting),
        Err(ErrorCode::Busy.into())
    );
    let limit = ReadLimit::try_from(1).unwrap();
    core.with_log_access(&alice, uart.as_str(), &lease, limit, || ())
        .unwrap();
    core.stand_release(&alice, &lease).unwrap();
    assert_eq!(
        core.job(&alice, &queued.id).unwrap().state,
        JobState::Canceled
    );
    assert_eq!(
        core.dispatch_exchange(&alice, &queued.id, || panic!("stale work ran")),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(
        core.with_log_access(&alice, uart.as_str(), &lease, limit, || panic!(
            "stale log read ran"
        )),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert!(core.active_log_leases().unwrap().is_empty());
    core.stand_channel_confirm_stopped(&other).unwrap();
    let replay = core.queue_exchange(&alice, &spec).unwrap();
    assert!(!replay.created);
    assert_eq!(replay.job.id, queued.id);
    spec.lease_id = core.stand_acquire(&bob, &main, ttl(15)).unwrap().lease_id;
    assert_eq!(
        core.queue_exchange(&alice, &spec),
        Err(ErrorCode::InvalidArgument.into())
    );
    assert_eq!(
        core.with_log_access(&bob, uart.as_str(), &lease, limit, || panic!(
            "foreign log read ran"
        )),
        Err(ErrorCode::Forbidden.into())
    );
}

#[test]
fn uncertain_exchange_stops_admission_on_other_uart_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let mut core = open_channels(&path, TestClock::default());
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let main = id("main");
    let lease = core.stand_acquire(&alice, &main, ttl(15)).unwrap().lease_id;
    let uart = core
        .stand_channel_opening(&alice, &lease, &id("bench-uart-01"))
        .unwrap();
    let spec = ExchangeSpec {
        device_id: id("analyzer-uart"),
        lease_id: lease.clone(),
        test_profile_id: id("fixed-profile"),
        timeout_ms: 100,
        idempotency_key: id("fixed-key"),
    };
    let job = core.queue_exchange(&alice, &spec).unwrap().job;
    core.start_exchange(&alice, &job.id).unwrap();
    let result = core
        .dispatch_exchange(&alice, &job.id, || Completion::Uncertain)
        .unwrap();
    assert_eq!(result.state, JobState::OutcomeUnknown);
    assert_eq!(
        core.stand_channel_authorize(&alice, &uart),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert!(core.stand_tick().unwrap()[0].stop_required);
    core.stand_channel_confirm_stopped(&uart).unwrap();
    drop(core);
    let mut recovered = open_channels(&path, TestClock::default());
    assert_eq!(
        recovered.stand_get(&alice, &lease).unwrap().state,
        StandLeaseState::RecoveryRequired
    );
    assert_eq!(
        recovered.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(recovered.queue_exchange(&alice, &spec).unwrap().job, result);
    let before = recovered.blocked_group("analyzer").unwrap().unwrap();
    let plan = recovered.plan_stand_reconciliation(&main).unwrap();
    assert_eq!(
        plan.blocked_groups().collect::<Vec<_>>(),
        vec![&id("analyzer")]
    );
    let members: Vec<_> = plan.members().cloned().collect();
    let approval = JournalContext::new(id("unix-uid-42"), id("approval-job-block"));
    recovered
        .apply_stand_reconciliation(&plan, &approval, &members)
        .unwrap();
    assert_eq!(
        recovered.stand_get(&alice, &lease).unwrap().state,
        StandLeaseState::Restarted
    );
    assert_eq!(recovered.blocked_group("analyzer").unwrap(), Some(before));
    assert_eq!(recovered.queue_exchange(&alice, &spec).unwrap().job, result);
    assert_eq!(
        recovered.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
}

#[test]
fn stand_reconciliation_rejects_incomplete_stale_and_replayed_evidence_and_audits_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let mut core = open_channels(&path, TestClock::default());
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let approval = JournalContext::new(id("unix-uid-42"), id("approval-channel"));
    let main = id("main");
    let uart = id("bench-uart-01");
    let lease = core.stand_acquire(&alice, &main, ttl(60)).unwrap().lease_id;
    let permit = core.stand_channel_opening(&alice, &lease, &uart).unwrap();
    core.stand_channel_opened(&alice, &permit).unwrap();
    core.stand_channel_uncertain(&permit).unwrap();
    let old_plan = core.plan_stand_reconciliation(&main).unwrap();
    let members: Vec<_> = old_plan.members().cloned().collect();
    drop(core);

    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_operator_audit BEFORE INSERT ON stand_lease_audit
         WHEN NEW.principal_id = 'unix-uid-42'
         BEGIN SELECT RAISE(IGNORE); END;",
        )
        .unwrap();
    let mut core = open_channels(&path, TestClock::default());
    let plan = core.plan_stand_reconciliation(&main).unwrap();
    assert_eq!(plan.revision(), old_plan.revision());
    assert_ne!(plan.epoch(), old_plan.epoch());
    assert_eq!(
        core.apply_stand_reconciliation(&old_plan, &approval, &members),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(
        core.apply_stand_reconciliation(&plan, &approval, &members[..members.len() - 1]),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    core.observe("analyzer-uart", ready("replacement")).unwrap();
    core.observe("analyzer-uart", ready("analyzer-uart"))
        .unwrap();
    assert_eq!(
        core.apply_stand_reconciliation(&plan, &approval, &members),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert_eq!(
        core.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    let plan = core.plan_stand_reconciliation(&main).unwrap();
    assert_eq!(
        core.apply_stand_reconciliation(&plan, &approval, &members),
        Err(JournalError::Unavailable)
    );
    drop(core);
    let db = Connection::open(&path).unwrap();
    let channel: String = db
        .query_row("SELECT state FROM stand_channels", [], |row| row.get(0))
        .unwrap();
    assert_eq!(channel, "uncertain");
    db.execute_batch("DROP TRIGGER reject_operator_audit")
        .unwrap();
    drop(db);

    let mut core = open_channels(&path, TestClock::default());
    assert_eq!(
        core.stand_get(&alice, &lease).unwrap().state,
        StandLeaseState::RecoveryRequired
    );
    assert_eq!(
        core.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    let plan = core.plan_stand_reconciliation(&main).unwrap();
    core.apply_stand_reconciliation(&plan, &approval, &members)
        .unwrap();
    assert_eq!(
        core.stand_get(&alice, &lease).unwrap().state,
        StandLeaseState::Restarted
    );
    assert_eq!(core.stand_current(&alice, &main).unwrap(), None);
    assert_eq!(
        core.stand_channel_authorize(&alice, &permit),
        Err(ErrorCode::LeaseExpired.into())
    );
    let successor = core.stand_acquire(&bob, &main, ttl(15)).unwrap().lease_id;
    assert!(core.stand_channel_opening(&bob, &successor, &uart).is_ok());
    assert_eq!(
        core.apply_stand_reconciliation(&plan, &approval, &members),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    drop(core);
    let audit: (String, String, String, u64) = Connection::open(&path)
        .unwrap()
        .query_row(
            "SELECT action, lease_id, request_id, epoch FROM stand_lease_audit
             WHERE principal_id = 'unix-uid-42'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        audit,
        (
            "restarted".into(),
            lease.as_str().into(),
            "approval-channel".into(),
            plan.epoch()
        )
    );
}

#[test]
fn multi_group_acquire_has_one_winner_and_one_group_stand_is_independent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let core = Arc::new(Mutex::new(open(&path, TestClock::default())));
    let start = Arc::new(Barrier::new(2));
    let [alice, bob] = ["alice", "bob"].map(|principal| {
        let core = core.clone();
        let start = start.clone();
        thread::spawn(move || {
            start.wait();
            core.lock().unwrap().stand_acquire(
                &context(principal, Role::Tester),
                &id("main"),
                ttl(15),
            )
        })
    });
    let results = [alice.join().unwrap(), bob.join().unwrap()];
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(results.contains(&Err(ErrorCode::Busy.into())));
    let lease = results.into_iter().find_map(Result::ok).unwrap();
    assert_eq!(lease.group_ids, vec![id("analyzer"), id("bench-board-01")]);
    assert_eq!(
        lease
            .interfaces
            .iter()
            .map(|interface| interface.device_id.clone())
            .collect::<Vec<_>>(),
        vec![id("analyzer"), id("bench-probe-01"), id("bench-uart-01")]
    );
    assert!(lease.interfaces.iter().all(|member| member.generation == 1));

    let mut core = core.lock().unwrap();
    let bob = context("bob", Role::Tester);
    let spare = core.stand_acquire(&bob, &id("spare"), ttl(15)).unwrap();
    assert_eq!(spare.group_ids, vec![id("bench-usb-01")]);
    for device in [
        "bench-uart-01",
        "bench-probe-01",
        "analyzer",
        "bench-usb-01",
    ] {
        assert!(core.get_device(&bob, &id(device)).unwrap().leased);
        assert_eq!(
            core.acquire(
                &bob,
                &AcquireRequest {
                    device_id: id(device),
                    ttl_seconds: ttl(15),
                }
            ),
            Err(ErrorCode::InvalidArgument.into())
        );
    }
    assert_eq!(
        core.renew(&bob, &spare.lease_id, ttl(30)),
        Err(ErrorCode::InvalidArgument.into())
    );
    assert_eq!(
        core.release(&bob, &spare.lease_id),
        Err(ErrorCode::InvalidArgument.into())
    );
    let owner = if core.stand_get(&bob, &lease.lease_id).is_ok() {
        bob
    } else {
        context("alice", Role::Tester)
    };
    assert_eq!(
        core.queue_read(&owner, "bench-uart-01", &lease.lease_id),
        Err(ErrorCode::NotFound.into())
    );
}

#[test]
fn stream_bit_is_durable_and_only_visible_to_allowlisted_testers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let config = LEGACY_CONFIG.replace(
        r#""read_logs", "approved_test_exchange""#,
        r#""read_logs", "approved_test_exchange", "uart_stream""#,
    );
    assert!(Config::parse(&config).is_err());
    let stands = STANDS.replace(
        "id = \"main\"",
        "id = \"main\"\nuart_stream_principals = [\"alice\"]",
    );
    let alice = context("alice", Role::Tester);
    let observer = context("alice", Role::Observer);
    let bob = context("bob", Role::Tester);
    let uart = id("bench-uart-01");
    let mut core = GatewayCore::open_stand(
        &path,
        stand_catalog_from(&config, &stands),
        TestClock::default(),
    )
    .unwrap();
    for device in ["bench-uart-01", "bench-probe-01", "analyzer"] {
        core.observe(device, ready(device)).unwrap();
    }
    let configured = vec![
        Capability::ReadLogs,
        Capability::ApprovedTestExchange,
        Capability::UartStream,
    ];
    let legacy = configured[..2].to_vec();
    assert_eq!(
        core.get_device(&alice, &uart).unwrap().capabilities,
        configured
    );
    assert!(
        core.get_device(&observer, &uart)
            .unwrap()
            .capabilities
            .is_empty()
    );
    assert_eq!(core.get_device(&bob, &uart).unwrap().capabilities, legacy);
    let first = core.stand_acquire(&alice, &id("main"), ttl(15)).unwrap();
    assert_eq!(first.interfaces[2].capabilities, configured);
    let released = core.stand_release(&observer, &first.lease_id).unwrap();
    assert!(released.interfaces[2].capabilities.is_empty());
    let second = core.stand_acquire(&bob, &id("main"), ttl(15)).unwrap();
    assert_eq!(second.interfaces[2].capabilities, legacy);
    drop(core);
    let connection = Connection::open(&path).unwrap();
    let mut query = connection
        .prepare("SELECT capabilities FROM stand_lease_interfaces WHERE device_id = 'bench-uart-01' ORDER BY lease_id")
        .unwrap();
    let masks = query
        .query_map([], |row| row.get::<_, u8>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(masks, [19, 19]);
    assert!(
        connection
            .execute("UPDATE stand_lease_interfaces SET capabilities = 32", [])
            .is_err()
    );
    assert!(
        connection
            .execute(
                "UPDATE stand_lease_interfaces SET capabilities = 16 WHERE kind = 'debug_probe'",
                [],
            )
            .is_err()
    );
    drop(query);
    drop(connection);
    let mut core = GatewayCore::open_stand(
        &path,
        stand_catalog_from(&config, &stands),
        TestClock::default(),
    )
    .unwrap();
    assert_eq!(
        core.stand_get(&alice, &first.lease_id).unwrap().interfaces[2].capabilities,
        configured
    );

    let legacy_path = dir.path().join("legacy.sqlite");
    let mut legacy_core = GatewayCore::open(&legacy_path, catalog(), TestClock::default()).unwrap();
    legacy_core
        .observe(uart.as_str(), ready("legacy-uart"))
        .unwrap();
    legacy_core
        .acquire(
            &alice,
            &AcquireRequest {
                device_id: uart,
                ttl_seconds: ttl(15),
            },
        )
        .unwrap();
    drop(legacy_core);
    let connection = Connection::open(&legacy_path).unwrap();
    let mask: u8 = connection
        .query_row(
            "SELECT capabilities FROM lease_members WHERE device_id = 'bench-uart-01'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(mask, 3);
    assert!(
        connection
            .execute("UPDATE lease_members SET capabilities = 16", [])
            .is_err()
    );
}

#[test]
fn ttl_owner_role_and_idempotent_release_preserve_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let clock = TestClock::default();
    let mut core = open(&dir.path().join("stand.sqlite"), clock.clone());
    let alice = context("alice", Role::Tester);
    let observer = context("alice", Role::Observer);
    let bob = context("bob", Role::Tester);
    let main = id("main");
    assert_eq!(
        core.stand_acquire(&observer, &main, ttl(15)),
        Err(ErrorCode::Forbidden.into())
    );
    let first = core.stand_acquire(&alice, &main, ttl(15)).unwrap();
    assert_eq!(
        core.stand_get(&bob, &first.lease_id),
        Err(ErrorCode::Forbidden.into())
    );
    assert_eq!(
        core.stand_release(&bob, &first.lease_id),
        Err(ErrorCode::Forbidden.into())
    );
    assert_eq!(core.stand_current(&bob, &main).unwrap(), None);
    let observed = core.stand_current(&observer, &main).unwrap().unwrap();
    assert_eq!(observed.lease_id, first.lease_id);
    assert_eq!(observed.state, StandLeaseState::Active);
    assert_eq!(
        core.stand_renew(&observer, &first.lease_id, ttl(15)),
        Err(ErrorCode::Forbidden.into())
    );
    clock.0.store(14, Ordering::SeqCst);
    let renewed = core.stand_renew(&alice, &first.lease_id, ttl(15)).unwrap();
    assert_eq!(renewed.deadline, Duration::from_secs(29));
    assert_eq!(renewed.interfaces, first.interfaces);
    clock.0.store(15, Ordering::SeqCst);
    assert_eq!(
        core.stand_acquire(&bob, &main, ttl(15)),
        Err(ErrorCode::Busy.into())
    );
    clock.0.store(29, Ordering::SeqCst);
    assert_eq!(
        core.stand_renew(&alice, &first.lease_id, ttl(15)),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(core.stand_current(&alice, &main).unwrap(), None);
    let successor = core.stand_acquire(&bob, &main, ttl(15)).unwrap();
    assert_eq!(
        core.stand_release(&observer, &first.lease_id)
            .unwrap()
            .state,
        StandLeaseState::Expired
    );
    assert_eq!(
        core.stand_current(&bob, &main).unwrap(),
        Some(successor.clone())
    );
    let released = core.stand_release(&bob, &successor.lease_id).unwrap();
    assert_eq!(released.state, StandLeaseState::Released);
    assert_eq!(released.expires_in, Duration::ZERO);
    assert_eq!(
        core.stand_release(&bob, &successor.lease_id).unwrap(),
        released
    );

    let old = core.stand_acquire(&alice, &main, ttl(15)).unwrap();
    core.observe("analyzer", ready("replacement")).unwrap();
    assert_eq!(
        core.stand_get(&alice, &old.lease_id).unwrap().state,
        StandLeaseState::Revoked
    );
    let new = core.stand_acquire(&bob, &main, ttl(15)).unwrap();
    assert_eq!(
        new.interfaces[0].generation,
        old.interfaces[0].generation + 1
    );
}

#[test]
fn restart_preserves_group_recovery_and_invalidates_epoch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    let alice = context("alice", Role::Tester);
    let bob = context("bob", Role::Tester);
    let old = {
        let mut core = open(&path, TestClock::default());
        core.stand_acquire(&alice, &id("main"), ttl(60)).unwrap()
    };
    // Journal fixture: one block in the analyzer group makes all of main
    // unavailable, even though the board and spare groups have no blocks.
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "INSERT INTO jobs VALUES
                ('old-job', 1, 'alice', 'old-call', 'analyzer', 'analyzer', 'outcome_unknown');
             INSERT INTO blocks VALUES (7, 'analyzer', 'old-job', 'cleanup_failed');",
        )
        .unwrap();
    let mut core = open(&path, TestClock::default());
    assert_eq!(core.epoch(), old.epoch + 1);
    let block = core.blocked_group("analyzer").unwrap().unwrap();
    assert_eq!(block.revision, 7);
    assert_eq!(block.job_id, id("old-job"));
    assert_eq!(block.reason, BlockReason::CleanupFailed);
    assert_eq!(core.blocked_group("bench-board-01").unwrap(), None);
    let restarted = core.stand_release(&alice, &old.lease_id).unwrap();
    assert_eq!(restarted.state, StandLeaseState::Restarted);
    assert_eq!(restarted.interfaces, old.interfaces);
    assert_eq!(
        core.stand_renew(&alice, &old.lease_id, ttl(15)),
        Err(ErrorCode::LeaseExpired.into())
    );
    assert_eq!(
        core.stand_acquire(&bob, &id("main"), ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
    assert!(
        core.get_device(&bob, &id("bench-probe-01"))
            .unwrap()
            .reconciliation_required
    );
    assert!(core.stand_acquire(&bob, &id("spare"), ttl(15)).is_ok());
    assert_eq!(core.blocked_group("analyzer").unwrap(), Some(block.clone()));
    drop(core);
    // A restart converts an unfinished job in a different group into a second
    // recovery record without replacing the first.
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "INSERT INTO jobs VALUES
                ('running-job', 2, 'alice', 'running-call', 'bench-uart-01', 'bench-board-01', 'running');",
        )
        .unwrap();
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.blocked_group("bench-board-01")
            .unwrap()
            .unwrap()
            .reason,
        BlockReason::RestartedOperation
    );
    assert_eq!(core.blocked_group("analyzer").unwrap(), Some(block));
    assert_eq!(
        core.stand_acquire(&bob, &id("main"), ttl(15)),
        Err(ErrorCode::OutcomeUnknown.into())
    );
}

#[test]
fn schema_and_registration_mismatches_leave_existing_database_bytes_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let legacy = dir.path().join("legacy.sqlite");
    let mut journal = SafetyJournal::open(&legacy, catalog()).unwrap();
    let owner = dutkit_core::storage::JournalContext::new(id("alice"), id("setup"));
    let job = journal.record_queued(&owner, "bench-uart-01").unwrap();
    journal.record_started(&owner, job.id.as_str()).unwrap();
    journal
        .record_finished(
            &owner,
            job.id.as_str(),
            dutkit_core::storage::Completion::Uncertain,
        )
        .unwrap();
    let block = journal.blocked_group("bench-board-01").unwrap();
    drop(journal);
    let original = fs::read(&legacy).unwrap();
    assert_eq!(&original[60..64], &3_i32.to_be_bytes());
    assert!(matches!(
        GatewayCore::open_stand(&legacy, stand_catalog(STANDS), TestClock::default()),
        Err(JournalError::IncompatibleDatabase)
    ));
    assert_eq!(fs::read(&legacy).unwrap(), original);
    let legacy_journal = SafetyJournal::open(&legacy, catalog()).unwrap();
    assert_eq!(
        legacy_journal.blocked_group("bench-board-01").unwrap(),
        block
    );
    drop(legacy_journal);

    let wrong = dir.path().join("wrong-mode.sqlite");
    assert!(matches!(
        GatewayCore::open(&wrong, stand_catalog(STANDS), TestClock::default()),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    ));
    assert!(matches!(
        GatewayCore::open_stand(&wrong, catalog(), TestClock::default()),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    ));
    assert!(!wrong.exists());

    let stand = dir.path().join("stand.sqlite");
    drop(open(&stand, TestClock::default()));
    let original = fs::read(&stand).unwrap();
    assert_eq!(&original[60..64], &4_i32.to_be_bytes());
    assert!(matches!(
        GatewayCore::open(&stand, catalog(), TestClock::default()),
        Err(JournalError::IncompatibleDatabase)
    ));
    let renamed = STANDS.replace("\"main\"", "\"renamed\"");
    assert!(matches!(
        GatewayCore::open_stand(&stand, stand_catalog(&renamed), TestClock::default()),
        Err(JournalError::RegistryChanged)
    ));
    let moved = STANDS
        .replace(r#""bench-board-01", "analyzer""#, r#""bench-board-01""#)
        .replace(r#""bench-usb-01""#, r#""bench-usb-01", "analyzer""#);
    assert!(matches!(
        GatewayCore::open_stand(&stand, stand_catalog(&moved), TestClock::default()),
        Err(JournalError::RegistryChanged)
    ));
    assert_eq!(fs::read(&stand).unwrap(), original);
}

#[test]
fn metadata_only_stand_layout_is_not_implicitly_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metadata-only.sqlite");
    drop(open(&path, TestClock::default()));
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "DROP TRIGGER require_stand_stop_before_retirement; DROP TABLE stand_channels;",
        )
        .unwrap();
    let original = fs::read(&path).unwrap();
    assert_eq!(&original[60..64], &4_i32.to_be_bytes());
    assert!(matches!(
        GatewayCore::open_stand(&path, stand_catalog(STANDS), TestClock::default()),
        Err(JournalError::IncompatibleDatabase)
    ));
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn failed_interface_insert_rolls_back_the_whole_reservation_and_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stand.sqlite");
    drop(open(&path, TestClock::default()));
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_later_interface BEFORE INSERT ON stand_lease_interfaces
             WHEN NEW.device_id = 'bench-uart-01'
             BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;",
        )
        .unwrap();
    let alice = context("alice", Role::Tester);
    let mut core = open(&path, TestClock::default());
    assert_eq!(
        core.stand_acquire(&alice, &id("main"), ttl(15)),
        Err(JournalError::Unavailable)
    );
    assert_eq!(
        core.stand_acquire(&alice, &id("spare"), ttl(15)),
        Err(JournalError::Unavailable)
    );
    drop(core);
    let connection = Connection::open(&path).unwrap();
    for table in [
        "stand_leases",
        "stand_lease_interfaces",
        "stand_lease_audit",
    ] {
        let rows: i64 = connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 0, "{table}");
    }
    let last_lease: i64 = connection
        .query_row("SELECT next_lease FROM metadata", [], |row| row.get(0))
        .unwrap();
    assert_eq!(last_lease, 0);
    connection
        .execute_batch("DROP TRIGGER reject_later_interface")
        .unwrap();
    drop(connection);
    assert!(
        open(&path, TestClock::default())
            .stand_acquire(&alice, &id("main"), ttl(15))
            .is_ok()
    );
}
