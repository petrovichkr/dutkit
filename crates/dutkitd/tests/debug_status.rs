use dutkit_core::{
    clock::MonotonicClock, config::Config, policy::Role, resources::DeviceCatalog,
    storage::JournalError,
};
use dutkit_hardware::MockFault;
use dutkit_protocol::{DebugServiceState, DeviceAvailability, ErrorCode, Id};
use dutkitd::{
    auth::CredentialAuthority,
    worker::{MockDebugService, MockDevice, MockWorker, WorkerError},
};

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}
fn catalog(with_status: bool) -> DeviceCatalog {
    let config = include_str!("../../../config/lab.example.toml");
    let config = if with_status {
        config.to_owned()
    } else {
        config.replace("permissions = [\"status\"]", "permissions = []")
    };
    DeviceCatalog::from_config(&Config::parse(&config).unwrap())
}
fn error(code: ErrorCode) -> WorkerError {
    WorkerError::Core(JournalError::Domain(code))
}

#[tokio::test]
async fn explicit_mock_service_is_distinct_from_probe_and_fresh_after_offline() {
    let dir = tempfile::tempdir().unwrap();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("observer"), Role::Observer).unwrap();
    let worker = MockWorker::start_authenticated(
        dir.path().join("db"),
        catalog(true),
        MonotonicClock::default(),
        vec![MockDevice::new(
            id("bench-probe-01"),
            "private-probe".into(),
            vec![],
        )],
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential.clone()).unwrap();
    let status = client
        .debug_status(id("r"), id("bench-probe-01"))
        .await
        .unwrap();
    assert_eq!(status.probe_availability, DeviceAvailability::Ready);
    assert_eq!(status.service_state, DebugServiceState::NotConfigured);
    for (running, expected) in [
        (true, DebugServiceState::Running),
        (false, DebugServiceState::Stopped),
    ] {
        worker
            .control()
            .set_debug_service(id("bench-probe-01"), Some(MockDebugService { running }))
            .await
            .unwrap();
        assert_eq!(
            client
                .debug_status(id("r"), id("bench-probe-01"))
                .await
                .unwrap()
                .service_state,
            expected
        );
    }
    worker
        .control()
        .set_debug_service(
            id("bench-probe-01"),
            Some(MockDebugService { running: true }),
        )
        .await
        .unwrap();
    worker
        .control()
        .set_fault(id("bench-probe-01"), Some(MockFault::Offline))
        .await
        .unwrap();
    let offline = client
        .debug_status(id("r"), id("bench-probe-01"))
        .await
        .unwrap();
    assert_eq!(offline.probe_availability, DeviceAvailability::Offline);
    assert_eq!(offline.service_state, DebugServiceState::Unknown);
    worker
        .control()
        .set_fault(id("bench-probe-01"), None)
        .await
        .unwrap();
    assert_eq!(
        client
            .debug_status(id("r"), id("bench-probe-01"))
            .await
            .unwrap()
            .service_state,
        DebugServiceState::Running
    );
    worker
        .control()
        .set_identity(id("bench-probe-01"), "replacement-private-probe".into())
        .await
        .unwrap();
    assert_eq!(
        client
            .debug_status(id("r"), id("bench-probe-01"))
            .await
            .unwrap()
            .service_state,
        DebugServiceState::Unknown
    );
    worker
        .control()
        .set_identity(id("bench-probe-01"), "private-probe".into())
        .await
        .unwrap();
    assert_eq!(
        client
            .debug_status(id("r"), id("bench-probe-01"))
            .await
            .unwrap()
            .service_state,
        DebugServiceState::Unknown
    );
    worker
        .control()
        .set_debug_service(
            id("bench-probe-01"),
            Some(MockDebugService { running: false }),
        )
        .await
        .unwrap();
    assert_eq!(
        client
            .debug_status(id("r"), id("bench-probe-01"))
            .await
            .unwrap()
            .service_state,
        DebugServiceState::Stopped
    );
    worker
        .control()
        .set_fault(id("bench-probe-01"), Some(MockFault::Timeout))
        .await
        .unwrap();
    let faulted = client
        .debug_status(id("r"), id("bench-probe-01"))
        .await
        .unwrap();
    assert_eq!(faulted.probe_availability, DeviceAvailability::Faulted);
    assert_eq!(faulted.service_state, DebugServiceState::Unknown);
    assert_eq!(
        client.debug_status(id("r"), id("bench-uart-01")).await,
        Err(error(ErrorCode::Forbidden))
    );
    assert_eq!(
        client.debug_status(id("r"), id("bench-usb-01")).await,
        Err(error(ErrorCode::Forbidden))
    );
    assert_eq!(
        client.debug_status(id("r"), id("missing")).await,
        Err(error(ErrorCode::NotFound))
    );
    let view = client
        .get_device(id("r"), id("bench-probe-01"))
        .await
        .unwrap();
    assert!(!view.leased && !view.executing);
    authority.revoke(&credential).unwrap();
    assert_eq!(
        client.debug_status(id("r"), id("bench-probe-01")).await,
        Err(error(ErrorCode::Unauthorized))
    );
    let report = worker.shutdown().await.unwrap();
    assert!(report.read_attempts.values().all(|n| *n == 0));
    assert!(report.exchange_attempts.values().all(|n| *n == 0));
    let database = rusqlite::Connection::open(dir.path().join("db")).unwrap();
    for table in ["jobs", "leases"] {
        assert_eq!(
            database
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
}

#[tokio::test]
async fn status_capability_is_mandatory_even_for_configured_service() {
    let dir = tempfile::tempdir().unwrap();
    let authority = CredentialAuthority::new();
    let credential = authority.issue(id("observer"), Role::Observer).unwrap();
    let worker = MockWorker::start_authenticated(
        dir.path().join("db"),
        catalog(false),
        MonotonicClock::default(),
        vec![
            MockDevice::new(id("bench-probe-01"), "private-probe".into(), vec![])
                .with_debug_service(Some(MockDebugService { running: true })),
        ],
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let client = worker.authenticated_client(credential).unwrap();
    assert_eq!(
        client.debug_status(id("r"), id("bench-probe-01")).await,
        Err(error(ErrorCode::Forbidden))
    );
    worker.shutdown().await.unwrap();
}

#[tokio::test]
async fn wrong_fixture_kind_fails_before_database_creation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let result = MockWorker::start(
        path.clone(),
        catalog(true),
        MonotonicClock::default(),
        vec![
            MockDevice::new(id("bench-uart-01"), "private-uart".into(), vec![])
                .with_debug_service(Some(MockDebugService { running: true })),
        ],
        8,
    )
    .await;
    assert!(matches!(
        result,
        Err(WorkerError::Core(JournalError::Domain(
            ErrorCode::InvalidArgument
        )))
    ));
    assert!(!path.exists());
}
