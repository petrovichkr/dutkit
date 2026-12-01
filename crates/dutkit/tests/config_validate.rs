use std::process::Command;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_dutkit"))
}

#[test]
fn validates_without_tty_and_outputs_only_safe_json() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/lab.example.yaml");
    let output = cli()
        .args(["--output", "json", "config", "validate", "--file", path])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["devices"], 3);
    assert_eq!(value["data"]["physical_resource_groups"], 2);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(!text.contains("REPLACE_WITH"));
    assert!(!text.contains("/dev/"));
}

#[test]
fn malformed_secret_input_never_leaks_to_either_stream_or_changes_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret-path.yaml");
    let bytes = b"schema_version: 1\nsecret-token: super-sensitive-token\n";
    std::fs::write(&path, bytes).unwrap();
    let output = cli()
        .args(["config", "validate", "--output", "json", "--file"])
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(value["error"]["retryable"], false);
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains("super-sensitive-token"));
        assert!(!text.contains("secret-path"));
    }
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn rejects_nonregular_missing_oversized_and_non_utf8_files() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing");
    let oversized = dir.path().join("large");
    let invalid = dir.path().join("invalid");
    std::fs::write(&oversized, vec![b' '; 1_048_577]).unwrap();
    std::fs::write(&invalid, [255]).unwrap();
    for path in [dir.path(), &missing, &oversized, &invalid] {
        let output = cli()
            .args(["config", "validate", "--file"])
            .arg(path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
    }
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&invalid, &link).unwrap();
        let output = cli()
            .args(["config", "validate", "--file"])
            .arg(link)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
}

#[test]
fn argument_errors_are_noninteractive_and_help_does_not_claim_network_support() {
    let output = cli().args(["config", "validate"]).output().unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    let help = cli().arg("--help").output().unwrap();
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(
        String::from_utf8(help.stdout)
            .unwrap()
            .contains("network client not yet implemented")
    );
    let unknown = cli().arg("health").output().unwrap();
    assert_eq!(unknown.status.code(), Some(2));
    assert!(unknown.stdout.is_empty());
}
