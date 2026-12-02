#![cfg(target_os = "linux")]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn private_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

fn bundle(parent: &std::path::Path) -> std::path::PathBuf {
    let path = parent.join("bundle.toml");
    fs::write(&path, "schema_version = 1\nversion = 'v1'\n[[files]]\npath = 'config.toml'\ncontent = 'DO_NOT_ECHO_CONTENT'\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    path
}

#[test]
fn cli_setup_plan_is_metadata_only_and_writes_nothing() {
    let root = private_root();
    let input = private_root();
    let bundle = bundle(input.path());
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "managed", "setup", "--plan", "--root"])
        .arg(root.path()).arg("--bundle").arg(&bundle).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["scope"], "managed_files_plan_only");
    assert_eq!(value["data"]["applied"], false);
    assert_eq!(value["data"]["plan_digest"].as_str().unwrap().len(), 64);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("DO_NOT_ECHO_CONTENT"));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn cli_inspect_empty_private_root_is_local_and_read_only() {
    let root = private_root();
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "--endpoint", "http://127.0.0.1:1", "managed", "inspect", "--root"])
        .arg(root.path()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"]["status"]["owned"], serde_json::json!([]));
    assert_eq!(value["data"]["status"]["needs_recovery"], false);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn cli_conflict_and_application_flags_never_modify_foreign_files() {
    let root = private_root();
    let input = private_root();
    let bundle = bundle(input.path());
    fs::write(root.path().join("config.toml"), b"DO_NOT_ECHO_CONTENT").unwrap();
    for extra in [None, Some("--apply"), Some("--yes")] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dutkit"));
        command.args(["--output", "json", "managed", "setup", "--plan", "--root"])
            .arg(root.path()).arg("--bundle").arg(&bundle);
        if let Some(extra) = extra { command.arg(extra); }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("DO_NOT_ECHO_CONTENT"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("DO_NOT_ECHO_CONTENT"));
        assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"DO_NOT_ECHO_CONTENT");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
