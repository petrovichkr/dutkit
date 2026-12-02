use dutkit_core::{
    clock::MonotonicClock, config::Config, policy::Role, resources::DeviceCatalog,
    storage::JobState,
};
use dutkit_protocol::{AcquireRequest, Id, TestExchangeRequest};
use dutkitd::{
    auth::CredentialAuthority,
    worker::{MockDevice, MockWorker},
};

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}

#[tokio::test]
async fn startup_rejects_unknown_duplicate_and_non_uart_profiles_before_creating_database() {
    for (device, profiles) in [
        ("bench-uart-01", vec![id("unknown")]),
        (
            "bench-uart-01",
            vec![id("mock-loopback-v1"), id("mock-loopback-v1")],
        ),
        ("bench-usb-01", vec![id("mock-loopback-v1")]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let catalog = DeviceCatalog::from_config(
            &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
        );
        let result = MockWorker::start(
            path.clone(),
            catalog,
            MonotonicClock::default(),
            vec![
                MockDevice::new(id(device), "identity".into(), vec![]).with_test_profiles(profiles),
            ],
            8,
        )
        .await;
        assert!(result.is_err());
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn exchange_is_disabled_by_default_and_cannot_elevate_configured_capabilities() {
    for capability in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let text = include_str!("../../../config/lab.example.toml").replace(
            "[\"read_logs\", \"approved_test_exchange\"]",
            if capability {
                "[\"read_logs\", \"approved_test_exchange\"]"
            } else {
                "[\"read_logs\"]"
            },
        );
        let catalog = DeviceCatalog::from_config(&Config::parse(&text).unwrap());
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id("alice"), Role::Tester).unwrap();
        let fixture = MockDevice::new(id("bench-uart-01"), "uart".into(), vec![]);
        let fixture = if capability {
            fixture
        } else {
            fixture.with_test_profiles(vec![id("mock-loopback-v1")])
        };
        let worker = MockWorker::start_authenticated(
            path.clone(),
            catalog,
            MonotonicClock::default(),
            vec![fixture],
            8,
            authority.authenticator(),
        )
        .await
        .unwrap();
        let client = worker.authenticated_client(credential).unwrap();
        let lease = client
            .acquire(
                id("acquire"),
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: Default::default(),
                },
            )
            .await
            .unwrap();
        let request = TestExchangeRequest {
            device_id: id("bench-uart-01"),
            lease_id: lease.lease_id,
            test_profile_id: id("mock-loopback-v1"),
            timeout_ms: Default::default(),
            idempotency_key: id("key"),
        };
        let error = client
            .test_exchange(id("submit"), request)
            .await
            .unwrap_err();
        assert_eq!(
            error,
            dutkitd::worker::WorkerError::Core(dutkit_core::storage::JournalError::Domain(
                if capability {
                    dutkit_protocol::ErrorCode::InvalidArgument
                } else {
                    dutkit_protocol::ErrorCode::Forbidden
                }
            ))
        );
        assert_eq!(
            worker.shutdown().await.unwrap().exchange_attempts["bench-uart-01"],
            0
        );
        let db = rusqlite::Connection::open(path).unwrap();
        let jobs: u64 = db
            .query_row("SELECT count(*) FROM jobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(jobs, 0);
    }
}

#[tokio::test]
async fn authenticated_exchange_is_queued_deduplicated_and_never_uses_fixture_read() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    );
    let authority = CredentialAuthority::new();
    let token = authority.issue(id("alice"), Role::Tester).unwrap();
    let fixture = MockDevice::new(id("bench-uart-01"), "mock-uart".into(), vec![])
        .with_test_profiles(vec![id("mock-loopback-v1")]);
    let worker = MockWorker::start_authenticated(
        dir.path().join("db"),
        catalog,
        MonotonicClock::default(),
        vec![fixture],
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(token).unwrap();
    let lease = client
        .acquire(
            id("acquire"),
            AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .await
        .unwrap();
    let request = TestExchangeRequest {
        device_id: id("bench-uart-01"),
        lease_id: lease.lease_id,
        test_profile_id: id("mock-loopback-v1"),
        timeout_ms: Default::default(),
        idempotency_key: id("exact-key"),
    };
    let first = client
        .test_exchange(id("submit"), request.clone())
        .await
        .unwrap();
    assert_eq!(first.state, JobState::Queued);
    let again = client.test_exchange(id("repeat"), request).await.unwrap();
    assert_eq!(first.id, again.id);
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 0);
    assert_eq!(report.exchange_attempts["bench-uart-01"], 1);
}
