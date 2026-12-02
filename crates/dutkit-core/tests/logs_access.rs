use dutkit_core::{clock::MonotonicClock, config::Config, gateway::{AccessContext, GatewayCore}, policy::Role, resources::{DeviceCatalog, DeviceIdentity, ObservationState}};
use dutkit_protocol::{AcquireRequest, Id, ReadLimit};

fn id(s: &str) -> Id { Id::try_from(s.to_owned()).unwrap() }

#[test]
fn logs_callback_requires_fresh_owned_lease_and_does_not_create_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = DeviceCatalog::from_config(&Config::parse(include_str!("../../../config/lab.example.yaml")).unwrap());
    let mut core = GatewayCore::open(&dir.path().join("db"), catalog, MonotonicClock::default()).unwrap();
    for device in ["bench-uart-01", "bench-probe-01", "bench-usb-01"] {
        core.observe(device, ObservationState::Ready { identity: DeviceIdentity::try_from(device.to_owned()).unwrap() }).unwrap();
    }
    let alice = AccessContext::new(id("alice"), Role::Tester, id("request"));
    let bob = AccessContext::new(id("bob"), Role::Tester, id("request"));
    let lease = core.acquire(&alice, &AcquireRequest { device_id: id("bench-uart-01"), ttl_seconds: Default::default() }).unwrap();
    let mut calls = 0;
    core.with_log_access(&alice, "bench-uart-01", &lease.lease_id, ReadLimit::default(), || { calls += 1; }).unwrap();
    assert_eq!(calls, 1);
    assert!(core.with_log_access(&bob, "bench-uart-01", &lease.lease_id, ReadLimit::default(), || { calls += 1; }).is_err());
    core.release(&alice, &lease.lease_id).unwrap();
    assert!(core.with_log_access(&alice, "bench-uart-01", &lease.lease_id, ReadLimit::default(), || { calls += 1; }).is_err());
    assert_eq!(calls, 1);
}
