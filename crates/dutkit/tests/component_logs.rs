use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "logs"])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn unsupported_components_fail_before_reading_any_plan() {
    for component in ["gateway", "hardware"] {
        let output = run(&[
            "--component",
            component,
            "--topology",
            "/missing/PRIVATE_PLAN",
            "--host",
            "PRIVATE_HOST",
        ]);
        assert_eq!(output.status.code(), Some(2));
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(result["error"]["code"], "INVALID_ARGUMENT");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(!text.contains("PRIVATE"));
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn unavailable_transport_plan_fails_without_exposing_inputs() {
    let output = run(&[
        "--component",
        "transport",
        "--topology",
        "/missing/PRIVATE_PLAN",
        "--host",
        "PRIVATE_HOST",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "INVALID_ARGUMENT");
    assert!(
        !String::from_utf8(output.stdout)
            .unwrap()
            .contains("PRIVATE")
    );
}

#[test]
fn parser_requires_explicit_scope_and_bounded_limit() {
    for args in [
        vec![],
        vec!["--component", "transport"],
        vec![
            "--component",
            "transport",
            "--topology",
            "missing",
            "--host",
            "compute",
            "--limit",
            "0",
        ],
        vec![
            "--component",
            "transport",
            "--topology",
            "missing",
            "--host",
            "compute",
            "--limit",
            "201",
        ],
        vec![
            "--component",
            "transport",
            "--topology",
            "missing",
            "--host",
            "compute",
            "--follow",
        ],
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn explicit_plan_without_transport_units_returns_honest_empty_scope() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let topology = root.path().join("topology.toml");
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "init", "--topology"])
        .arg(&topology)
        .output()
        .unwrap();
    assert!(output.status.success());
    let file = topology.to_str().unwrap();
    // The sample bastion has sshd policy files, but no initiating transport unit.
    let output = run(&[
        "--component",
        "transport",
        "--topology",
        file,
        "--host",
        "bastion",
    ]);
    assert!(output.status.success());
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let data = &result["data"];
    assert_eq!(data["no_transport_units"], true);
    assert_eq!(data["units"], serde_json::json!([]));
    assert_eq!(data["entries"], serde_json::json!([]));
    assert_eq!(data["visible_entries_only"], true);
    assert_eq!(data["history_complete"], false);
    assert_eq!(data["remote_host_verified"], false);
    assert_eq!(data["installed_ownership_verified"], false);
    assert_eq!(data["services_changed"], false);
    assert_eq!(data["raw_messages_included"], false);
    std::fs::set_permissions(&topology, std::fs::Permissions::from_mode(0o644)).unwrap();
    let output = run(&[
        "--component",
        "transport",
        "--topology",
        file,
        "--host",
        "bastion",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["error"]["code"], "INVALID_ARGUMENT");
}
