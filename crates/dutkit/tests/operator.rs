#![cfg(target_os = "linux")]
use std::process::Command;

#[test]
fn operator_recovery_help_and_noninteractive_confirmation_fail_closed() {
    let help = Command::new(env!("CARGO_BIN_EXE_dutkit")).args(["operator", "reconcile", "--help"]).output().unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--socket"));
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit")).args([
        "operator", "reconcile", "bench-board-01", "--socket", "/no-such-private/operator.sock",
    ]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive confirmation"));
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit")).args([
        "operator", "reconcile", "bench-board-01", "--socket", "/no-such-private/operator.sock", "--yes", "SECRET-ARGUMENT",
    ]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("SECRET-ARGUMENT"));
}
