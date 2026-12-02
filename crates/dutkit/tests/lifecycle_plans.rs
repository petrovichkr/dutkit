// Compile the helpers before main.rs is wired by the integrating parent.
#[path = "../src/lifecycle_cli.rs"]
mod lifecycle_cli;

use clap::{Parser, Subcommand};
use lifecycle_cli::{DoctorArgs, InitArgs, SetupArgs};

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    Setup(SetupArgs),
    Init(InitArgs),
    Doctor(DoctorArgs),
}

#[tokio::test]
async fn uninstall_helper_requires_explicit_plan_before_local_observation() {
    let args = lifecycle_cli::UninstallArgs {
        topology: "/not-read".into(),
        host: "compute".into(),
        plan: false,
        apply: false,
        recover: false,
    };
    assert_eq!(lifecycle_cli::os_setup_cli::uninstall(&args, true).await, 2);
}

#[test]
fn doctor_checks_always_explain_the_required_role_and_next_action() {
    let checks = serde_json::to_value(lifecycle_cli::doctor_checks()).unwrap();
    for check in checks.as_array().unwrap() {
        assert!(
            check["required_role"]
                .as_str()
                .is_some_and(|role| !role.is_empty())
        );
        assert!(check["hint"].as_str().is_some_and(|hint| !hint.is_empty()));
        assert!(["pass", "warn", "fail", "skipped"].contains(&check["status"].as_str().unwrap()));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn actual_cli_creates_draft_then_reports_review_only_setup_and_doctor() {
    use std::process::Command;
    let root = tempfile::tempdir().unwrap();
    let topology = root.path().join("topology.toml");
    let run = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_dutkit"))
            .args(["--output", "json"])
            .args(arguments)
            .output()
            .unwrap()
    };
    let file = topology.to_str().unwrap();
    let created = run(&["init", "--topology", file]);
    assert!(created.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&created.stdout).unwrap()["data"]["services_changed"],
        false
    );
    let original = std::fs::read(&topology).unwrap();
    let rejected = run(&["setup", "--topology", file, "--host", "compute"]);
    assert_eq!(rejected.status.code(), Some(2));
    assert_eq!(std::fs::read(&topology).unwrap(), original);
    let plan = run(&["setup", "--topology", file, "--host", "compute", "--plan"]);
    assert!(
        plan.status.success(),
        "{}",
        String::from_utf8_lossy(&plan.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&plan.stdout).unwrap();
    assert_eq!(plan["data"]["host"], "compute");
    assert_eq!(plan["data"]["target_os"], "debian13");
    assert!(!plan["data"]["files"].as_array().unwrap().is_empty());
    let doctor = run(&["doctor", "--topology", file, "--host", "compute"]);
    assert!(doctor.status.success());
    let doctor: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(doctor["ok"], true);
    assert_eq!(std::fs::read(&topology).unwrap(), original);
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn setup_requires_explicit_mode_and_rejects_unconditional_approval() {
    assert!(
        Cli::try_parse_from([
            "test",
            "setup",
            "--topology",
            "topology.toml",
            "--host",
            "compute"
        ])
        .is_err()
    );
    assert!(
        Cli::try_parse_from([
            "test",
            "setup",
            "--topology",
            "topology.toml",
            "--host",
            "compute",
            "--plan"
        ])
        .is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "test",
            "setup",
            "--topology",
            "topology.toml",
            "--host",
            "compute",
            "--apply"
        ])
        .is_ok()
    );
    assert!(
        Cli::try_parse_from([
            "test",
            "setup",
            "--topology",
            "topology.toml",
            "--host",
            "compute",
            "--plan",
            "--yes"
        ])
        .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn exclusive_private_draft_then_review_only_setup_and_doctor() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("topology.toml");
    assert_eq!(
        lifecycle_cli::init(
            &InitArgs {
                topology: path.clone()
            },
            true
        )
        .await,
        0
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let original = std::fs::read(&path).unwrap();
    assert!(lifecycle_cli::create_draft(&path).is_err());
    let plan = lifecycle_cli::load_plan(&path, "compute").unwrap();
    let value = serde_json::to_value(&plan).unwrap();
    assert_eq!(value["target_os"], "debian13");
    assert_eq!(value["roles"][0], "compute");
    assert_eq!(value["steps"][0]["kind"], "ssh");
    assert!(!value["files"].as_array().unwrap().is_empty());
    assert!(
        value["package_checks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|check| check["status"] == "not_checked")
    );
    assert_eq!(
        lifecycle_cli::setup(
            &SetupArgs {
                topology: path.clone(),
                host: "compute".into(),
                plan: true,
                apply: false,
                local: false,
                start: false,
            },
            true
        )
        .await,
        0
    );
    assert_eq!(
        lifecycle_cli::setup(
            &SetupArgs {
                topology: path.clone(),
                host: "compute".into(),
                plan: false,
                apply: false,
                local: false,
                start: false,
            },
            true
        )
        .await,
        2
    );
    assert_eq!(
        lifecycle_cli::doctor(
            &DoctorArgs {
                topology: path.clone(),
                host: "compute".into(),
                gateway: false,
                local: false,
            },
            true
        )
        .await,
        0
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 1);
    let checks = lifecycle_cli::doctor_checks();
    assert_eq!(checks.iter().filter(|c| c.status == "pass").count(), 1);
    assert!(
        checks
            .iter()
            .filter(|c| c.id != "topology_plan")
            .all(|c| c.status == "skipped")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn refuses_symlinks_unsafe_parents_nonregular_large_inputs_and_echoed_secrets() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("topology.toml");
    lifecycle_cli::create_draft(&path).unwrap();
    let link = root.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(lifecycle_cli::create_draft(&link).is_err());
    assert!(lifecycle_cli::load_plan(&link, "compute").is_err());
    let dirlink = root.path().join("dirlink");
    symlink(root.path(), &dirlink).unwrap();
    assert!(lifecycle_cli::create_draft(&dirlink.join("other.toml")).is_err());
    assert!(lifecycle_cli::create_draft(&root.path().join("draft/.")).is_err());
    assert!(lifecycle_cli::load_plan(&dirlink.join("topology.toml"), "compute").is_err());
    assert!(lifecycle_cli::load_plan(root.path(), "compute").is_err());
    std::fs::write(&path, "DO_NOT_ECHO = 'secret'").unwrap();
    let error = lifecycle_cli::load_plan(&path, "DO_NOT_ECHO").unwrap_err();
    assert!(!error.contains("DO_NOT_ECHO"));
    std::fs::write(&path, vec![b'x'; 1_048_577]).unwrap();
    assert!(lifecycle_cli::load_plan(&path, "compute").is_err());
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(lifecycle_cli::create_draft(&root.path().join("unsafe.toml")).is_err());
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
}
