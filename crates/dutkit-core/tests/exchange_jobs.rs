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

fn ready(core: &mut GatewayCore<ManualClock>) {
    for device in ["bench-uart-01", "bench-probe-01", "bench-usb-01"] {
        core.observe(device, ObservationState::Ready {
            identity: DeviceIdentity::try_from(device.to_owned()).unwrap(),
        }).unwrap();
    }
}

fn spec(core: &mut GatewayCore<ManualClock>, owner: &AccessContext) -> ExchangeSpec {
    let lease = core.acquire(owner, &AcquireRequest {
        device_id: id("bench-uart-01"), ttl_seconds: Default::default(),
    }).unwrap();
    ExchangeSpec {
        device_id: id("bench-uart-01"), lease_id: lease.lease_id,
        test_profile_id: id("mock-ping"), timeout_ms: 1000, idempotency_key: id("key"),
    }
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
    assert_eq!(core.queue_exchange(&alice, &changed), Err(JournalError::Domain(ErrorCode::InvalidArgument)));
}

#[test]
fn execution_is_once_and_uses_exchange_policy() {
    let dir = tempfile::tempdir().unwrap();
    let alice = context("alice");
    let mut core = GatewayCore::open(&dir.path().join("db"), catalog(), ManualClock::default()).unwrap();
    ready(&mut core);
    let spec = spec(&mut core, &alice);
    let job = core.queue_exchange(&alice, &spec).unwrap().job;
    let revoked = AccessContext::new(id("alice"), Role::Observer, id("revoked"));
    assert_eq!(core.queue_exchange(&revoked, &spec), Err(JournalError::Domain(ErrorCode::Forbidden)));
    assert!(core.start_exchange(&revoked, &job.id).is_err());
    core.start_exchange(&alice, &job.id).unwrap();
    let mut calls = 0;
    assert!(core.dispatch_exchange(&revoked, &job.id, || { calls += 1; Completion::SafeSuccess }).is_err());
    let completed = core.dispatch_exchange(&alice, &job.id, || { calls += 1; Completion::SafeSuccess }).unwrap();
    assert_eq!(completed.state, JobState::Succeeded);
    assert!(core.dispatch_exchange(&alice, &job.id, || { calls += 1; Completion::SafeSuccess }).is_err());
    assert_eq!(calls, 1);
    assert_eq!(core.exchange_spec(&alice, &job.id).unwrap(), spec);
    assert!(core.exchange_spec(&context("bob"), &job.id).is_err());
}
