use dutkit_core::{clock::Clock, storage::JournalError};
use dutkit_core::{
    clock::MonotonicClock,
    config::Config,
    gateway::{AccessContext, GatewayCore},
    policy::Role,
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
};
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, ReadLimit};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

#[derive(Clone, Default)]
struct StepClock {
    now: Arc<AtomicU64>,
    step: Arc<AtomicBool>,
}
impl Clock for StepClock {
    fn elapsed(&self) -> Duration {
        if self.step.load(Ordering::SeqCst) {
            Duration::from_secs(self.now.fetch_add(60, Ordering::SeqCst))
        } else {
            Duration::from_secs(self.now.load(Ordering::SeqCst))
        }
    }
}

#[test]
fn logs_callback_rechecks_ttl_after_validation_commit() {
    let dir = tempfile::tempdir().unwrap();
    let clock = StepClock::default();
    let catalog = DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    );
    let mut core = GatewayCore::open(&dir.path().join("db"), catalog, clock.clone()).unwrap();
    for device in ["bench-uart-01", "bench-probe-01", "bench-usb-01"] {
        core.observe(
            device,
            ObservationState::Ready {
                identity: DeviceIdentity::try_from(device.to_owned()).unwrap(),
            },
        )
        .unwrap();
    }
    let alice = AccessContext::new(id("alice"), Role::Tester, id("request"));
    let lease = core
        .acquire(
            &alice,
            &AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .unwrap();
    clock.step.store(true, Ordering::SeqCst);
    let mut called = false;
    assert_eq!(
        core.with_log_access(
            &alice,
            "bench-uart-01",
            &lease.lease_id,
            ReadLimit::default(),
            || {
                called = true;
            }
        ),
        Err(JournalError::Domain(ErrorCode::LeaseExpired))
    );
    assert!(!called);
}

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}

#[test]
fn logs_callback_requires_fresh_owned_lease_and_does_not_create_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let configuration = include_str!("../../../config/lab.example.toml")
        .replace("max_read_bytes = 8192", "max_read_bytes = 4096");
    let catalog = DeviceCatalog::from_config(&Config::parse(&configuration).unwrap());
    let mut core =
        GatewayCore::open(&dir.path().join("db"), catalog, MonotonicClock::default()).unwrap();
    for device in ["bench-uart-01", "bench-probe-01", "bench-usb-01"] {
        core.observe(
            device,
            ObservationState::Ready {
                identity: DeviceIdentity::try_from(device.to_owned()).unwrap(),
            },
        )
        .unwrap();
    }
    let alice = AccessContext::new(id("alice"), Role::Tester, id("request"));
    let bob = AccessContext::new(id("bob"), Role::Tester, id("request"));
    let lease = core
        .acquire(
            &alice,
            &AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .unwrap();
    let mut calls = 0;
    core.with_log_access(
        &alice,
        "bench-uart-01",
        &lease.lease_id,
        ReadLimit::default(),
        || {
            calls += 1;
        },
    )
    .unwrap();
    assert_eq!(calls, 1);
    let observer = AccessContext::new(id("alice"), Role::Observer, id("observer-request"));
    assert_eq!(
        core.with_log_access(
            &observer,
            "bench-uart-01",
            &lease.lease_id,
            ReadLimit::default(),
            || {
                calls += 1;
            }
        ),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        core.with_log_access(
            &alice,
            "bench-uart-01",
            &lease.lease_id,
            ReadLimit::try_from(8192).unwrap(),
            || {
                calls += 1;
            }
        ),
        Err(JournalError::Domain(ErrorCode::InvalidArgument))
    );
    assert!(
        core.with_log_access(
            &bob,
            "bench-uart-01",
            &lease.lease_id,
            ReadLimit::default(),
            || {
                calls += 1;
            }
        )
        .is_err()
    );
    core.release(&alice, &lease.lease_id).unwrap();
    assert!(
        core.with_log_access(
            &alice,
            "bench-uart-01",
            &lease.lease_id,
            ReadLimit::default(),
            || {
                calls += 1;
            }
        )
        .is_err()
    );
    assert_eq!(calls, 1);
    drop(core);
    let db = rusqlite::Connection::open(dir.path().join("db")).unwrap();
    let jobs: u64 = db
        .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(jobs, 0);
}
