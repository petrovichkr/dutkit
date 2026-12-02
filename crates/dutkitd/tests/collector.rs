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
        vec![
            MockDevice::new(id("bench-uart-01"), "uart".into(), vec![])
                .with_log_source(Some(MockLogSource::MockUartTicksV1))
                .with_test_profiles(vec![id("mock-loopback-v1")]),
        ],
        8,
        authority.authenticator(),
    )
    .await
    .unwrap();
    let control = worker.control();
    assert_eq!(
        control
            .collection_attempts(id("bench-uart-01"))
            .await
            .unwrap(),
        0
    );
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
    // Leave the worker genuinely idle: two ticks must precede even the first
    // read-only counter request, not merely precede the first logs request.
    tokio::time::timeout(Duration::from_secs(5), async {
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert!(
            control
                .collection_attempts(id("bench-uart-01"))
                .await
                .unwrap()
                >= 2
        );
    })
    .await
    .unwrap();
    let output = client
        .read_logs(
            id("logs"),
            ReadLogsRequest {
                device_id: id("bench-uart-01"),
                lease_id: lease.lease_id,
                cursor: None,
                limit_bytes: Default::default(),
            },
        )
        .await
        .unwrap();
    assert!(output.data_base64.starts_with("AP9UCgD/VAo"));
    assert!(output.untrusted);
    let report = worker.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 0);
    assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
    let db = rusqlite::Connection::open(path).unwrap();
    let jobs: u64 = db
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(jobs, 0);
    let audit: u64 = db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    let leases: u64 = db
        .query_row("SELECT count(*) FROM lease_audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(audit, 0);
    assert_eq!(leases, 1); // acquire only; no per-tick audit or payload
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn private_startup_parses_only_the_fixed_opt_in_without_creating_db_on_rejection() {
    use dutkitd::startup::{PreparedGateway, StartupPaths};
    use std::{fs, os::unix::fs::PermissionsExt};
    for (device, bytes, source, valid) in [
        ("bench-uart-01", "[]", "\"mock-uart-ticks-v1\"", true),
        ("bench-uart-01", "[]", "\"unknown\"", false),
        ("bench-usb-01", "[]", "\"mock-uart-ticks-v1\"", false),
        ("bench-uart-01", "[1]", "\"mock-uart-ticks-v1\"", false),
        (
            "bench-uart-01",
            "[]",
            "{\"profile\":\"mock-uart-ticks-v1\",\"period_ms\":1}",
            false,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let paths = StartupPaths {
            config: dir.path().join("lab.toml"),
            runtime_dir: dir.path().join("runtime"),
            credentials: dir.path().join("credentials.json"),
            fixtures: dir.path().join("fixtures.json"),
        };
        fs::create_dir(&paths.runtime_dir).unwrap();
        fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            &paths.config,
            include_str!("../../../config/lab.example.toml"),
        )
        .unwrap();
        fs::write(
            &paths.credentials,
            br#"{"schema_version":1,"credentials":[]}"#,
        )
        .unwrap();
        fs::write(&paths.fixtures, format!(r#"{{"schema_version":1,"devices":[{{"device_id":"{device}","identity":"uart","bytes":{bytes},"log_source":{source}}}]}}"#)).unwrap();
        for path in [&paths.config, &paths.credentials, &paths.fixtures] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let result = PreparedGateway::prepare(&paths, Some(0)).await;
        if valid {
            result.unwrap().shutdown().await.unwrap();
        } else {
            assert!(result.is_err());
            assert!(!paths.runtime_dir.join("runtime.sqlite").exists());
        }
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn file_bound_worker_retains_provider_and_refreshes_commands_without_a_timer_or_http() {
    use dutkitd::auth_file::{BearerRole, CredentialFile, FileCredentialProvider};
    use std::{fs, os::unix::fs::PermissionsExt, sync::Arc};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let bearer = file
        .issue(id("personal"), id("alice"), BearerRole::Tester)
        .unwrap();
    fs::write(&path, file.to_json().unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let provider = Arc::new(FileCredentialProvider::load(&path).unwrap());
    let credential = provider.resolver().resolve(bearer.expose_secret()).unwrap();
    let catalog = DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    );
    let worker = MockWorker::start_file_authenticated(
        dir.path().join("db"),
        catalog,
        MonotonicClock::default(),
        vec![MockDevice::new(id("bench-uart-01"), "uart".into(), vec![])],
        8,
        provider,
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
    file.revoke(&id("personal")).unwrap();
    let replacement = dir.path().join("replacement.json");
    fs::write(&replacement, file.to_json().unwrap()).unwrap();
    fs::set_permissions(&replacement, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(replacement, &path).unwrap();
    // Admission still has the old snapshot. Only the worker turn can notice.
    assert!(
        client
            .renew(id("renew"), lease.lease_id, Default::default())
            .await
            .is_err()
    );
    assert_eq!(
        worker.shutdown().await.unwrap().read_attempts["bench-uart-01"],
        0
    );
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
            if read_logs {
                "[\"read_logs\", \"approved_test_exchange\"]"
            } else {
                "[\"approved_test_exchange\"]"
            },
        );
        let result = MockWorker::start(
            path.clone(),
            DeviceCatalog::from_config(&Config::parse(&config).unwrap()),
            MonotonicClock::default(),
            vec![
                MockDevice::new(id(device), "identity".into(), bytes)
                    .with_log_source(Some(MockLogSource::MockUartTicksV1)),
            ],
            8,
        )
        .await;
        assert!(result.is_err());
        assert!(!path.exists());
    }
    assert!(serde_json::from_str::<MockLogSource>("\"unknown\"").is_err());
    assert!(serde_json::from_str::<MockLogSource>("\"mock-loopback-v1\"").is_err());
    assert!(
        serde_json::from_str::<MockLogSource>("{\"profile\":\"mock-uart-ticks-v1\",\"bytes\":[1]}")
            .is_err()
    );
}
