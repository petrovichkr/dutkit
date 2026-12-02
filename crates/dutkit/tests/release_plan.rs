//! Offline release review never contacts a gateway or executes a bundle.
use serde_json::Value;
use std::{net::TcpListener, process::Command};

#[test]
fn missing_bundle_is_a_safe_local_json_error_without_gateway_access() {
    let directory = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "--endpoint"])
        .arg(format!("http://{}", listener.local_addr().unwrap()))
        .args(["upgrade", "--plan", "--bundle-dir"])
        .arg(directory.path().join("private-missing-candidate"))
        .arg("--trusted-key-file")
        .arg(directory.path().join("private-missing-pin.toml"))
        .env_remove("DUTKIT_TOKEN_FILE")
        .env_remove("DUTKIT_TOKEN")
        .output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&output.stdout).expect("recognized local upgrade command must emit JSON");
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(error["error"]["retryable"], false);
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains("private-missing"));
    }
    assert!(listener.accept().is_err());
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn release_review_requires_plan_and_rejects_apply_download_and_database_controls() {
    let help = Command::new(env!("CARGO_BIN_EXE_dutkit")).args(["upgrade", "--help"]).output().unwrap();
    assert!(help.status.success());
    for flag in [None, Some("--apply"), Some("--yes"), Some("--url"), Some("--db"), Some("--migrate")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dutkit"));
        command.args(["upgrade", "--bundle-dir", "missing-bundle", "--trusted-key-file", "missing-pin.toml"]);
        if let Some(flag) = flag { command.args(["--plan", flag]); }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}
