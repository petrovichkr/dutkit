#![cfg(target_os = "linux")]

use std::{fs, os::unix::fs::PermissionsExt, process::Command};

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
    assert_eq!(fs::metadata(&store).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(dutkitd::auth_file::CredentialFile::read(&store).unwrap().credentials.is_empty());
}
