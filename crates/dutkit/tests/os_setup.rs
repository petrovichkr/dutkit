use std::process::Command;

#[test]
fn uninstall_cli_requires_one_mode_and_rejects_bypass_flags() {
    for flags in [
        vec![],
        vec!["--recover"],
        vec!["--plan", "--apply"],
        vec!["--plan", "--yes"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
            .args(["uninstall", "--topology", "/not-read", "--host", "compute"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn offline_setup_rejects_start_and_mutually_exclusive_modes() {
    for flags in [
        vec!["--plan", "--start"],
        vec!["--plan", "--apply"],
        vec!["--apply", "--yes"],
        vec!["--local"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
            .args(["setup", "--topology", "/not-read", "--host", "compute"])
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
    }
}

#[test]
fn apply_without_terminal_fails_before_topology_or_host_probes() {
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args([
            "--output",
            "json",
            "setup",
            "--topology",
            "/not-read",
            "--host",
            "compute",
            "--apply",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(matches!(
        value["error"]["code"].as_str(),
        Some("INTERACTIVE_REQUIRED" | "LOCAL_ROOT_REQUIRED")
    ));
}

#[test]
fn offline_plan_keeps_original_shape_and_new_os_mode_is_explicit() {
    let root = tempfile::tempdir().unwrap();
    let topology = root.path().join("topology.toml");
    let init = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["init", "--topology"])
        .arg(&topology)
        .output()
        .unwrap();
    assert!(init.status.success());
    let plan = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "setup", "--topology"])
        .arg(&topology)
        .args(["--host", "compute", "--plan"])
        .output()
        .unwrap();
    assert!(plan.status.success());
    let value: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert!(value["data"].get("os_setup").is_none());
    assert!(value["data"]["files"].is_array());
    assert!(value["data"]["routes"].is_array());
    let local = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "setup", "--topology"])
        .arg(&topology)
        .args(["--host", "compute", "--plan", "--local"])
        .output()
        .unwrap();
    // Draft is NAT, so even root must reject pure eligibility BEFORE OS probes.
    assert_eq!(local.status.code(), Some(2));
    let value: serde_json::Value = serde_json::from_slice(&local.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn actual_unprivileged_preview_and_apply_reject_before_reading_input() {
    use std::os::unix::process::CommandExt;
    for mode in [vec!["--plan", "--local"], vec!["--apply"]] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dutkit"));
        command
            .args([
                "--output",
                "json",
                "setup",
                "--topology",
                "/not-read",
                "--host",
                "compute",
            ])
            .args(mode);
        if rustix::process::geteuid().is_root() {
            // Drop privileges in the owned child only; no account/NSS lookup or
            // host configuration is involved.
            command.gid(65534).uid(65534);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["error"]["code"], "LOCAL_ROOT_REQUIRED");
    }
}
