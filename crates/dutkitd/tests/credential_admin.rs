#![cfg(target_os = "linux")]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn cli(store: &std::path::Path, action: &str, extra: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_dutkitd"))
        .args(["credentials", action, "--store"])
        .arg(store)
        .args(extra)
        .output()
        .unwrap()
}

fn private_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn issue(store: &std::path::Path, token: &std::path::Path, id: &str) -> std::process::Output {
    cli(
        store,
        "issue",
        &[
            "--credential-id",
            id,
            "--principal",
            "alice",
            "--role",
            "tester",
            "--token-file",
            token.to_str().unwrap(),
        ],
    )
}

fn failed(output: std::process::Output) {
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error["event"], "error");
}

#[test]
fn explicit_init_creates_private_store() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let store = dir.path().join("credentials.json");
    let output = Command::new(env!("CARGO_BIN_EXE_dutkitd"))
        .args(["credentials", "init", "--store"])
        .arg(&store)
        .output()
        .unwrap();
    assert!(output.status.success(), "init command must succeed");
    assert!(output.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(),
        serde_json::json!({"event":"credentials_initialized"})
    );
    assert_eq!(
        fs::metadata(&store).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(
        dutkitd::auth_file::CredentialFile::read(&store)
            .unwrap()
            .credentials
            .is_empty()
    );
}

#[test]
fn issue_resolves_and_revoke_invalidates_without_secret_output() {
    let dir = private_dir();
    let store = dir.path().join("store");
    let token_path = dir.path().join("token");
    assert!(cli(&store, "init", &[]).status.success());
    let issued = issue(&store, &token_path, "personal");
    assert!(issued.status.success());
    assert!(issued.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&issued.stdout).unwrap(),
        serde_json::json!({"event":"credential_issued"})
    );
    let records = dutkitd::auth_file::CredentialFile::read(&store).unwrap();
    assert_eq!(records.credentials[0].credential_id.as_str(), "personal");
    assert_eq!(records.credentials[0].principal.as_str(), "alice");
    assert_eq!(
        records.credentials[0].role,
        dutkitd::auth_file::BearerRole::Tester
    );
    assert_eq!(
        fs::metadata(&token_path).unwrap().permissions().mode() & 0o7777,
        0o600
    );
    let token = fs::read_to_string(&token_path).unwrap();
    assert_eq!(token.len(), 64);
    assert!(!String::from_utf8_lossy(&issued.stdout).contains(&token));
    assert!(!String::from_utf8_lossy(&fs::read(&store).unwrap()).contains(&token));
    let provider = dutkitd::auth_file::FileCredentialProvider::load(&store).unwrap();
    assert!(provider.resolver().resolve(&token).is_ok());
    let original = fs::read(&store).unwrap();
    failed(issue(&store, &dir.path().join("duplicate"), "personal"));
    assert!(!dir.path().join("duplicate").exists());
    assert_eq!(fs::read(&store).unwrap(), original);
    assert!(
        cli(&store, "revoke", &["--credential-id", "personal"])
            .status
            .success()
    );
    provider.reload().unwrap();
    assert!(provider.resolver().resolve(&token).is_err());
    failed(cli(&store, "revoke", &["--credential-id", "personal"]));
    assert!(fs::read_to_string(&token_path).unwrap() == token);
}

#[test]
fn concurrent_admin_children_preserve_all_records() {
    let dir = private_dir();
    let store = dir.path().join("store");
    assert!(cli(&store, "init", &[]).status.success());
    let children: Vec<_> = (0..12)
        .map(|i| {
            Command::new(env!("CARGO_BIN_EXE_dutkitd"))
                .args(["credentials", "issue", "--store"])
                .arg(&store)
                .args([
                    "--credential-id",
                    &format!("key-{i}"),
                    "--principal",
                    "alice",
                    "--role",
                    "observer",
                    "--token-file",
                ])
                .arg(dir.path().join(format!("token-{i}")))
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for child in children {
        assert!(child.wait_with_output().unwrap().status.success());
    }
    let file = dutkitd::auth_file::CredentialFile::read(&store).unwrap();
    assert_eq!(file.credentials.len(), 12);
    let provider = dutkitd::auth_file::FileCredentialProvider::load(&store).unwrap();
    for i in 0..12 {
        let token = fs::read_to_string(dir.path().join(format!("token-{i}"))).unwrap();
        assert!(provider.resolver().resolve(&token).is_ok());
    }
    assert!(
        cli(&store, "revoke", &["--credential-id", "key-5"])
            .status
            .success()
    );
    let remaining = dutkitd::auth_file::CredentialFile::read(&store).unwrap();
    assert_eq!(remaining.credentials.len(), 11);
    provider.reload().unwrap();
    for i in 0..12 {
        let token = fs::read_to_string(dir.path().join(format!("token-{i}"))).unwrap();
        assert!(provider.resolver().resolve(&token).is_ok() == (i != 5));
    }
}

#[test]
fn unsafe_token_parent_and_relative_paths_never_register() {
    let dir = private_dir();
    let store = dir.path().join("store");
    assert!(cli(&store, "init", &[]).status.success());
    let original = fs::read(&store).unwrap();
    let permissive = dir.path().join("public");
    fs::create_dir(&permissive).unwrap();
    fs::set_permissions(&permissive, fs::Permissions::from_mode(0o755)).unwrap();
    failed(issue(&store, &permissive.join("token"), "one"));
    assert!(!permissive.join("token").exists());
    failed(issue(&store, std::path::Path::new("relative-token"), "one"));
    failed(cli(std::path::Path::new("relative-store"), "init", &[]));
    assert_eq!(fs::read(&store).unwrap(), original);
}

#[test]
fn missing_malformed_readonly_and_existing_stores_fail_without_issuance() {
    let dir = private_dir();
    let store = dir.path().join("store");
    let token = dir.path().join("token");
    failed(issue(&store, &token, "one"));
    failed(cli(&store, "revoke", &["--credential-id", "one"]));
    assert!(!store.exists());
    assert!(!token.exists());
    fs::write(&store, b"foreign malformed bytes").unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o600)).unwrap();
    let original = fs::read(&store).unwrap();
    failed(cli(&store, "init", &[]));
    failed(issue(&store, &token, "one"));
    assert_eq!(fs::read(&store).unwrap(), original);
    assert!(!token.exists());
    fs::write(&store, b"{\"schema_version\":1,\"credentials\":[]}").unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o400)).unwrap();
    let original = fs::read(&store).unwrap();
    failed(issue(&store, &token, "one"));
    assert_eq!(fs::read(&store).unwrap(), original);
    assert!(!token.exists());
}

#[test]
fn existing_symlink_and_hardlink_token_outputs_are_preserved() {
    for kind in ["regular", "symlink", "hardlink"] {
        let dir = private_dir();
        let store = dir.path().join("store");
        let token = dir.path().join("token");
        let foreign = dir.path().join("foreign");
        assert!(cli(&store, "init", &[]).status.success());
        let original = fs::read(&store).unwrap();
        fs::write(&foreign, b"foreign-token-bytes").unwrap();
        match kind {
            "symlink" => std::os::unix::fs::symlink(&foreign, &token).unwrap(),
            "hardlink" => fs::hard_link(&foreign, &token).unwrap(),
            _ => fs::write(&token, b"foreign-token-bytes").unwrap(),
        }
        failed(issue(&store, &token, "one"));
        assert_eq!(fs::read(&token).unwrap(), b"foreign-token-bytes");
        assert_eq!(fs::read(&foreign).unwrap(), b"foreign-token-bytes");
        assert_eq!(fs::read(&store).unwrap(), original);
    }
}

#[test]
fn unsafe_store_lock_and_parent_paths_fail_closed() {
    for kind in [
        "symlink",
        "hardlink",
        "lock-symlink",
        "lock-hardlink",
        "lock-mode",
        "parent-mode",
        "parent-symlink",
        "oversized",
    ] {
        let dir = private_dir();
        let store = dir.path().join("store");
        let token = dir.path().join("token");
        assert!(cli(&store, "init", &[]).status.success());
        let original = fs::read(&store).unwrap();
        let foreign = dir.path().join("foreign");
        fs::write(&foreign, &original).unwrap();
        fs::set_permissions(&foreign, fs::Permissions::from_mode(0o600)).unwrap();
        let lock = dir.path().join("store.lock");
        match kind {
            "symlink" => {
                fs::remove_file(&store).unwrap();
                std::os::unix::fs::symlink(&foreign, &store).unwrap();
            }
            "hardlink" => {
                fs::remove_file(&store).unwrap();
                fs::hard_link(&foreign, &store).unwrap();
            }
            "lock-symlink" => {
                fs::remove_file(&lock).unwrap();
                std::os::unix::fs::symlink(&foreign, &lock).unwrap();
            }
            "lock-hardlink" => {
                fs::remove_file(&lock).unwrap();
                fs::hard_link(&foreign, &lock).unwrap();
            }
            "lock-mode" => fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).unwrap(),
            "parent-mode" => {
                fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap()
            }
            "parent-symlink" => {
                let alias = dir.path().join("alias");
                std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
                failed(issue(&alias.join("store"), &token, "one"));
            }
            "oversized" => {
                fs::write(&store, vec![b' '; 1_048_577]).unwrap();
            }
            _ => unreachable!(),
        }
        if kind != "parent-symlink" {
            failed(issue(&store, &token, "one"));
        }
        assert!(!token.exists());
        assert_eq!(fs::read(&foreign).unwrap(), original);
        if kind != "oversized" {
            assert_eq!(fs::read(&store).unwrap(), original);
        }
    }
}

#[test]
fn invalid_arguments_are_generic_json_without_echo() {
    let output = Command::new(env!("CARGO_BIN_EXE_dutkitd"))
        .args(["credentials", "issue", "--token", "DO-NOT-ECHO-SECRET"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()["message"],
        "invalid command arguments"
    );
}
