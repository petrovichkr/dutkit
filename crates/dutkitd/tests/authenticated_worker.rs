//! Requires the parent's module/start/run wiring; no transport or hardware here.
use dutkit_core::{
    clock::Clock,
    config::Config,
    policy::Role,
    resources::DeviceCatalog,
    storage::{JobState, JournalError},
};
use dutkit_protocol::{AcquireRequest, DeviceKind, ErrorCode, Id, ReadLimit, TtlSeconds};
use dutkitd::{
    auth::CredentialAuthority,
    worker::{FixtureReadRequest, MockDevice, MockWorker, WorkerError},
};
use std::time::Duration;

struct FixedClock;
impl Clock for FixedClock {
    fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
}

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}
fn domain(code: ErrorCode) -> WorkerError {
    WorkerError::Core(JournalError::Domain(code))
}
fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    )
}
fn devices() -> Vec<MockDevice> {
    vec![
        MockDevice::new(id("bench-uart-01"), "mock-uart".into(), vec![0, 255, b'\n']),
        MockDevice::new(id("bench-probe-01"), "mock-probe".into(), vec![]),
        MockDevice::new(id("bench-usb-01"), "mock-usb".into(), vec![]),
    ]
}
fn acquire() -> AcquireRequest {
    AcquireRequest {
        device_id: id("bench-uart-01"),
        ttl_seconds: TtlSeconds::try_from(15).unwrap(),
    }
}
fn read(lease_id: Id) -> FixtureReadRequest {
    FixtureReadRequest {
        device_id: id("bench-uart-01"),
        lease_id,
        limit: ReadLimit::try_from(2).unwrap(),
    }
}
async fn start(authority: &CredentialAuthority) -> (tempfile::TempDir, MockWorker) {
    let dir = tempfile::tempdir().unwrap();
    let worker = MockWorker::start_authenticated(
        dir.path().join("runtime.sqlite"),
        catalog(),
        FixedClock,
        devices(),
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    (dir, worker)
}

#[tokio::test(flavor = "current_thread")]
async fn typed_methods_use_bound_principal_not_request_id_and_settle_read() {
    let authority = CredentialAuthority::new();
    let alice_credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let bob_credential = authority.issue(id("bob"), Role::Tester).unwrap();
    let observer_credential = authority.issue(id("observer"), Role::Observer).unwrap();
    let (_dir, worker) = start(&authority).await;
    let alice = worker.authenticated_client(alice_credential).unwrap();
    let bob = worker.authenticated_client(bob_credential).unwrap();
    let observer = worker.authenticated_client(observer_credential).unwrap();
    assert_eq!(format!("{alice:?}"), "AuthenticatedClient([REDACTED])");
    let inventory = observer
        .list_devices(id("alice"), Some(DeviceKind::Uart))
        .await
        .unwrap();
    assert_eq!(inventory.len(), 1);
    assert_eq!(inventory[0].device_id, id("bench-uart-01"));
    let lease = alice.acquire(id("bob"), acquire()).await.unwrap();
    assert!(
        observer
            .get_device(id("alice"), id("bench-uart-01"))
            .await
            .unwrap()
            .leased
    );
    assert_eq!(
        bob.release(id("alice"), lease.lease_id.clone()).await,
        Err(domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        bob.renew(
            id("alice"),
            lease.lease_id.clone(),
            TtlSeconds::try_from(30).unwrap()
        )
        .await,
        Err(domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        bob.read(id("alice"), read(lease.lease_id.clone())).await,
        Err(domain(ErrorCode::Forbidden))
    );
    alice
        .renew(
            id("renew"),
            lease.lease_id.clone(),
            TtlSeconds::try_from(30).unwrap(),
        )
        .await
        .unwrap();
    let result = alice
        .read(id("bob"), read(lease.lease_id.clone()))
        .await
        .unwrap();
    assert_eq!(result.bytes, [0, 255]);
    assert!(result.truncated);
    assert_eq!(result.job.owner_id, id("alice"));
    assert_eq!(result.job.state, JobState::Succeeded);
    assert_eq!(
        alice
            .job(id("inspect"), result.job.id.clone())
            .await
            .unwrap(),
        result.job
    );
    assert_eq!(
        bob.job(id("alice"), result.job.id.clone()).await,
        Err(domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        bob.cancel(id("alice"), result.job.id.clone()).await,
        Err(domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        alice.cancel(id("cancel-completed"), result.job.id).await,
        Err(domain(ErrorCode::InvalidArgument))
    );
    alice.release(id("release"), lease.lease_id).await.unwrap();
    assert_eq!(
        worker
            .control()
            .attempts(id("bench-uart-01"))
            .await
            .unwrap(),
        1
    );
    worker.shutdown().await.unwrap();
    assert_eq!(
        alice.list_devices(id("closed"), None).await,
        Err(WorkerError::Closed)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn revoked_bound_client_rejects_every_method_without_core_or_adapter_work() {
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let (_dir, worker) = start(&authority).await;
    let client = worker.authenticated_client(credential.clone()).unwrap();
    let clone = client.clone();
    authority.revoke(&credential).unwrap();
    let unauthorized = domain(ErrorCode::Unauthorized);
    assert_eq!(
        client.list_devices(id("req"), None).await,
        Err(unauthorized.clone())
    );
    assert_eq!(
        client.get_device(id("req"), id("missing")).await,
        Err(unauthorized.clone())
    );
    assert_eq!(
        client.acquire(id("req"), acquire()).await,
        Err(unauthorized.clone())
    );
    assert_eq!(
        client
            .renew(id("req"), id("missing"), TtlSeconds::try_from(15).unwrap())
            .await,
        Err(unauthorized.clone())
    );
    assert_eq!(
        client.release(id("req"), id("missing")).await,
        Err(unauthorized.clone())
    );
    assert_eq!(
        client
            .submit_read(id("req"), read(id("missing")))
            .err()
            .unwrap(),
        unauthorized
    );
    assert_eq!(
        client.read(id("req"), read(id("missing"))).await,
        Err(domain(ErrorCode::Unauthorized))
    );
    assert_eq!(
        client.job(id("req"), id("missing")).await,
        Err(domain(ErrorCode::Unauthorized))
    );
    assert_eq!(
        clone.cancel(id("req"), id("missing")).await,
        Err(domain(ErrorCode::Unauthorized))
    );
    assert_eq!(
        worker.authenticated_client(credential).unwrap_err(),
        domain(ErrorCode::Unauthorized)
    );
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 0);
}

#[tokio::test(flavor = "current_thread")]
async fn role_change_uses_fresh_role_for_existing_client_and_preserves_safe_release() {
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let (_dir, worker) = start(&authority).await;
    let client = worker.authenticated_client(credential.clone()).unwrap();
    let lease = client.acquire(id("lease"), acquire()).await.unwrap();
    authority.change_role(&credential, Role::Observer).unwrap();
    assert_eq!(
        client.read(id("read"), read(lease.lease_id.clone())).await,
        Err(domain(ErrorCode::Forbidden))
    );
    assert_eq!(
        client
            .renew(
                id("renew"),
                lease.lease_id.clone(),
                TtlSeconds::try_from(15).unwrap()
            )
            .await,
        Err(domain(ErrorCode::Forbidden))
    );
    assert!(client.list_devices(id("inventory"), None).await.is_ok());
    client
        .release(id("safe-release"), lease.lease_id)
        .await
        .unwrap();
    assert_eq!(
        client.acquire(id("forbidden"), acquire()).await,
        Err(domain(ErrorCode::Forbidden))
    );
    authority.change_role(&credential, Role::Operator).unwrap();
    assert_eq!(
        client.acquire(id("operator-not-tester"), acquire()).await,
        Err(domain(ErrorCode::Forbidden))
    );
    authority.change_role(&credential, Role::Tester).unwrap();
    let lease = client.acquire(id("restored"), acquire()).await.unwrap();
    client.release(id("release"), lease.lease_id).await.unwrap();
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        0
    );
}

#[tokio::test(flavor = "current_thread")]
async fn worker_fixed_authority_rejects_foreign_credentials_and_unauthenticated_start() {
    let authority = CredentialAuthority::new();
    let foreign = CredentialAuthority::new();
    let credential = foreign.issue(id("alice"), Role::Tester).unwrap();
    let (_dir, worker) = start(&authority).await;
    assert_eq!(
        worker.authenticated_client(credential.clone()).unwrap_err(),
        domain(ErrorCode::Unauthorized)
    );
    let own = authority.issue(id("alice"), Role::Tester).unwrap();
    assert!(worker.authenticated_client(own.clone()).is_ok());
    worker.shutdown().await.unwrap();
    let dir = tempfile::tempdir().unwrap();
    let worker = MockWorker::start(
        dir.path().join("runtime.sqlite"),
        catalog(),
        FixedClock,
        devices(),
        8,
    )
    .await
    .unwrap();
    assert_eq!(
        worker.authenticated_client(own).unwrap_err(),
        WorkerError::Core(JournalError::Unavailable)
    );
    worker.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
async fn dropped_authenticated_read_reply_does_not_cancel_or_replay_admitted_work() {
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let (_dir, worker) = start(&authority).await;
    let client = worker.authenticated_client(credential).unwrap();
    let lease = client.acquire(id("lease"), acquire()).await.unwrap();
    drop(
        client
            .submit_read(id("lost-reply"), read(lease.lease_id))
            .unwrap(),
    );
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 1);
}

#[tokio::test(flavor = "current_thread")]
async fn poisoned_authority_maps_to_unavailable_and_never_touches_adapter() {
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let (_dir, worker) = start(&authority).await;
    let client = worker.authenticated_client(credential.clone()).unwrap();
    let auth = authority.authenticator();
    let ticket = auth.ticket(&credential, id("fault")).unwrap();
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            auth.dispatch(&ticket, |_| panic!("simulated authority fault"))
        }))
        .is_err()
    );
    assert_eq!(
        client.list_devices(id("request"), None).await,
        Err(WorkerError::Core(JournalError::Unavailable))
    );
    assert_eq!(
        worker.authenticated_client(credential).unwrap_err(),
        WorkerError::Core(JournalError::Unavailable)
    );
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        0
    );
}
