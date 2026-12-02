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
            "--component", component, "--topology", "/missing/PRIVATE_PLAN",
            "--host", "PRIVATE_HOST",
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
        "--component", "transport", "--topology", "/missing/PRIVATE_PLAN",
        "--host", "PRIVATE_HOST",
    ]);
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["error"]["code"], "INVALID_ARGUMENT");
    assert!(!String::from_utf8(output.stdout).unwrap().contains("PRIVATE"));
}

#[test]
fn parser_requires_explicit_scope_and_bounded_limit() {
    for args in [
        vec![],
        vec!["--component", "transport"],
        vec!["--component", "transport", "--topology", "missing", "--host", "compute", "--limit", "0"],
        vec!["--component", "transport", "--topology", "missing", "--host", "compute", "--limit", "201"],
        vec!["--component", "transport", "--topology", "missing", "--host", "compute", "--follow"],
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}
