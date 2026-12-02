#![cfg(target_os = "linux")]
use dutkitd::startup::{PreparedGateway, StartupPaths};
use std::{fs, os::unix::fs::PermissionsExt};

fn fixture() -> (tempfile::TempDir, StartupPaths) {
    let dir = tempfile::tempdir().unwrap();
    let paths = StartupPaths {
        config: dir.path().join("lab.yaml"),
        runtime_dir: dir.path().join("runtime"),
        credentials: dir.path().join("credentials.json"),
        fixtures: dir.path().join("fixtures.json"),
    };
    fs::create_dir(&paths.runtime_dir).unwrap();
    fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(
        &paths.config,
        include_str!("../../../config/lab.example.yaml"),
    )
    .unwrap();
    fs::write(
        &paths.credentials,
        br#"{"schema_version":1,"credentials":[]}"#,
    )
    .unwrap();
    fs::write(&paths.fixtures, br#"{"schema_version":1,"devices":[]}"#).unwrap();
    for path in [&paths.config, &paths.credentials, &paths.fixtures] {
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    (dir, paths)
}

#[tokio::test]
async fn private_startup_binds_loopback_and_keeps_database_guard_until_shutdown() {
    let (_dir, paths) = fixture();
    let gateway = PreparedGateway::prepare(&paths, Some(0)).await.unwrap();
    assert!(gateway.address().unwrap().ip().is_loopback());
    assert_ne!(gateway.address().unwrap().port(), 0);
    assert!(paths.runtime_dir.join("runtime.sqlite").is_file());
    assert!(
        paths
            .runtime_dir
            .join("runtime.sqlite.dutkit-lock")
            .is_file()
    );
    gateway.shutdown().await.unwrap();
    // The fd anchor must not leak after normal worker teardown.
    PreparedGateway::prepare(&paths, Some(0))
        .await
        .unwrap()
        .shutdown()
        .await
        .unwrap();
}

#[tokio::test]
async fn invalid_private_inputs_never_create_runtime_database() {
    for input in ["config", "credentials", "fixtures"] {
        let (_dir, paths) = fixture();
        let path = match input {
            "config" => &paths.config,
            "credentials" => &paths.credentials,
            _ => &paths.fixtures,
        };
        fs::write(path, b"secret-invalid-content").unwrap();
        let error = match PreparedGateway::prepare(&paths, Some(0)).await {
            Ok(_) => panic!("invalid input accepted"),
            Err(error) => error,
        };
        assert!(!error.to_string().contains("secret-invalid-content"));
        assert!(!paths.runtime_dir.join("runtime.sqlite").exists());
    }
}

#[tokio::test]
async fn port_conflict_does_not_open_database_or_rewrite_configuration() {
    let (_dir, paths) = fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let before = fs::read(&paths.config).unwrap();
    assert!(
        PreparedGateway::prepare(&paths, Some(listener.local_addr().unwrap().port()))
            .await
            .is_err()
    );
    assert!(!paths.runtime_dir.join("runtime.sqlite").exists());
    assert_eq!(fs::read(&paths.config).unwrap(), before);
}
