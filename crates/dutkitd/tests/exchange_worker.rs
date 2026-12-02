use dutkit_core::{clock::MonotonicClock, config::Config, resources::DeviceCatalog, policy::Role, storage::JobState};
use dutkit_protocol::{AcquireRequest, Id, TestExchangeRequest};
use dutkitd::{auth::CredentialAuthority, worker::{MockDevice, MockWorker}};

fn id(s: &str) -> Id { Id::try_from(s.to_owned()).unwrap() }

#[tokio::test]
async fn authenticated_exchange_is_queued_deduplicated_and_never_uses_fixture_read() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = DeviceCatalog::from_config(&Config::parse(include_str!("../../../config/lab.example.toml")).unwrap());
    let authority = CredentialAuthority::new();
    let token = authority.issue(id("alice"), Role::Tester).unwrap();
    let fixture = MockDevice::new(id("bench-uart-01"), "mock-uart".into(), vec![]).with_test_profiles(vec![id("mock-loopback-v1")]);
    let worker = MockWorker::start_authenticated(dir.path().join("db"), catalog, MonotonicClock::default(), vec![fixture], 8, authority.authenticator()).await.unwrap();
    let client = worker.authenticated_client(token).unwrap();
    let lease = client.acquire(id("acquire"), AcquireRequest { device_id:id("bench-uart-01"), ttl_seconds:Default::default() }).await.unwrap();
    let request = TestExchangeRequest { device_id:id("bench-uart-01"), lease_id:lease.lease_id, test_profile_id:id("mock-loopback-v1"), timeout_ms:Default::default(), idempotency_key:id("exact-key") };
    let first = client.test_exchange(id("submit"), request.clone()).await.unwrap();
    assert_eq!(first.state, JobState::Queued);
    let again = client.test_exchange(id("repeat"), request).await.unwrap();
    assert_eq!(first.id, again.id);
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 0);
    assert_eq!(report.exchange_attempts["bench-uart-01"], 1);
}
