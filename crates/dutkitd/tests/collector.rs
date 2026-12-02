use dutkit_core::{clock::MonotonicClock, config::Config, policy::Role, resources::DeviceCatalog};
use dutkit_protocol::{AcquireRequest, Id, ReadLogsRequest};
use dutkitd::{
    auth::CredentialAuthority,
    worker::{MockDevice, MockLogSource, MockWorker},
};
use std::time::Duration;

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}

#[tokio::test]
async fn idle_authenticated_worker_collects_without_logs_requests_or_read_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let catalog = DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    );
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let worker = MockWorker::start_authenticated(
        path.clone(),
        catalog,
        MonotonicClock::default(),
        vec![MockDevice::new(id("bench-uart-01"), "uart".into(), vec![])
            .with_log_source(Some(MockLogSource::MockUartTicksV1))],
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let control = worker.control();
    assert_eq!(control.collection_attempts(id("bench-uart-01")).await.unwrap(), 0);
    let client = worker.authenticated_client(credential).unwrap();
    let lease = client.acquire(id("acquire"), AcquireRequest {
        device_id: id("bench-uart-01"), ttl_seconds: Default::default(),
    }).await.unwrap();
    // Poll only a read-only local counter: no request can synthesize input.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if control.collection_attempts(id("bench-uart-01")).await.unwrap() >= 2 { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    let output = client.read_logs(id("logs"), ReadLogsRequest {
        device_id: id("bench-uart-01"), lease_id: lease.lease_id,
        cursor: None, limit_bytes: Default::default(),
    }).await.unwrap();
    assert!(output.data_base64.starts_with("AP9UCgD/VAo"));
    assert!(output.untrusted);
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 0);
    assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
    let db = rusqlite::Connection::open(path).unwrap();
    let jobs: u64 = db.query_row("SELECT count(*) FROM jobs", [], |r| r.get(0)).unwrap();
    assert_eq!(jobs, 0);
}

#[tokio::test]
async fn source_rejects_non_uart_missing_capability_and_fixture_combinations_before_database() {
    for (device, bytes, read_logs) in [
        ("bench-usb-01", vec![], true),
        ("bench-uart-01", vec![1], true),
        ("bench-uart-01", vec![], false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db");
        let config = include_str!("../../../config/lab.example.toml").replace(
            "[\"read_logs\", \"approved_test_exchange\"]",
            if read_logs { "[\"read_logs\", \"approved_test_exchange\"]" } else { "[\"approved_test_exchange\"]" },
        );
        let result = MockWorker::start(path.clone(), DeviceCatalog::from_config(&Config::parse(&config).unwrap()),
            MonotonicClock::default(), vec![MockDevice::new(id(device), "identity".into(), bytes)
                .with_log_source(Some(MockLogSource::MockUartTicksV1))], 8).await;
        assert!(result.is_err());
        assert!(!path.exists());
    }
    assert!(serde_json::from_str::<MockLogSource>("\"unknown\"").is_err());
    assert!(serde_json::from_str::<MockLogSource>("{\"profile\":\"mock-uart-ticks-v1\",\"bytes\":[1]}").is_err());
}
