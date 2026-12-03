use dutkit_core::{
    clock::Clock,
    config::Config,
    gateway::{AccessContext, GatewayCore},
    policy::Role,
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
    storage::{BlockReason, JournalError, SafetyJournal, StandLeaseState},
};
use dutkit_protocol::{AcquireRequest, Capability, ErrorCode, Id, TtlSeconds};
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
