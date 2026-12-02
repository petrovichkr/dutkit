#![cfg(target_os = "linux")]

// Compile the actual helpers before the integrating parent wires main.rs.
#[path = "../src/managed_cli.rs"]
mod managed_cli;

use clap::Parser;
use managed_cli::{BundlePlanArgs, ManagedCommand, PlanArgs, RootArgs};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[derive(Parser)]
struct HelperCli {
    #[command(subcommand)]
    command: ManagedCommand,
}

fn setup(root: &std::path::Path, bundle: &std::path::Path) -> ManagedCommand {
    ManagedCommand::Setup(BundlePlanArgs {
        target: PlanArgs {
            target: RootArgs {
                root: root.to_owned(),
            },
            plan: true,
            apply: false,
        },
        bundle: bundle.to_owned(),
    })
}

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
        .arg(root.path())
        .arg("--bundle")
        .arg(&bundle)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], true);
    assert_eq!(value["data"]["scope"], "private_managed_files");
    assert_eq!(value["data"]["applied"], false);
    assert_eq!(value["data"]["plan_digest"].as_str().unwrap().len(), 64);
    assert!(!String::from_utf8_lossy(&output.stdout).contains("DO_NOT_ECHO_CONTENT"));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn cli_inspect_empty_private_root_is_local_and_read_only() {
    let root = private_root();
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args([
            "--output",
            "json",
            "--endpoint",
            "http://127.0.0.1:1",
            "managed",
            "inspect",
            "--root",
        ])
        .arg(root.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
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
        command
            .args(["--output", "json", "managed", "setup", "--plan", "--root"])
            .arg(root.path())
            .arg("--bundle")
            .arg(&bundle);
        if let Some(extra) = extra {
            command.arg(extra);
        }
        let output = command.output().unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stdout).contains("DO_NOT_ECHO_CONTENT"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("DO_NOT_ECHO_CONTENT"));
        assert_eq!(
            fs::read(root.path().join("config.toml")).unwrap(),
            b"DO_NOT_ECHO_CONTENT"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}

#[test]
fn helper_parser_requires_roots_plans_and_local_bundles() {
    for operation in ["setup", "upgrade"] {
        assert!(
            HelperCli::try_parse_from(["test", operation, "--plan", "--bundle", "input.toml"])
                .is_err()
        );
        assert!(
            HelperCli::try_parse_from([
                "test",
                operation,
                "--root",
                "root",
                "--bundle",
                "input.toml"
            ])
            .is_err()
        );
        assert!(
            HelperCli::try_parse_from(["test", operation, "--root", "root", "--plan"]).is_err()
        );
        assert!(
            HelperCli::try_parse_from([
                "test",
                operation,
                "--root",
                "root",
                "--plan",
                "--bundle",
                "input.toml"
            ])
            .is_ok()
        );
    }
    for operation in ["rollback", "uninstall", "recover"] {
        assert!(HelperCli::try_parse_from(["test", operation, "--root", "root"]).is_err());
        assert!(HelperCli::try_parse_from(["test", operation, "--plan"]).is_err());
        assert!(HelperCli::try_parse_from(["test", operation, "--root", "root", "--plan"]).is_ok());
    }
    assert!(HelperCli::try_parse_from(["test", "inspect"]).is_err());
    assert!(HelperCli::try_parse_from(["test", "inspect", "--root", "root"]).is_ok());
    for flag in [
        "--apply",
        "--yes",
        "--source",
        "--command",
        "--show-content",
    ] {
        assert!(
            HelperCli::try_parse_from([
                "test",
                "setup",
                "--root",
                "root",
                "--plan",
                "--bundle",
                "input.toml",
                flag
            ])
            .is_err()
        );
    }
}

#[test]
fn helper_bundle_parser_is_strict_toml_and_bounded() {
    use dutkit_core::lifecycle::parse_bundle;
    let prefix = "schema_version=1\nversion='v1'\n";
    assert!(
        parse_bundle(format!("{prefix}[[files]]\npath='config'\ncontent='literal'\n").as_bytes())
            .is_ok()
    );
    for invalid in [
        "schema_version=2\nversion='v1'\nfiles=[]",
        "schema_version=1\nversion='v1'\nfiles=[]\nsource='https://invalid/'",
        "schema_version=1\nversion='v1'\n[[files]]\npath='config'\ncontent='secret'\ncommand='run'",
        "schema_version=1\nversion='v1'\n[[files]]\npath='config'",
        "schema_version=1\nversion='v1'\n[[files]]\npath='a//b'\ncontent='literal'",
        "schema_version=1\nversion='v1'\n[[files]]\npath='../config'\ncontent='literal'",
        "schema_version=1\nversion='v1'\n[[files]]\npath='/config'\ncontent='literal'",
        "schema_version=1\nversion='v1'\n[[files]]\npath='config'\ncontent='x'\n[[files]]\npath='config'\ncontent='x'",
        "{\"schema_version\":1,\"version\":\"v1\",\"files\":[]}",
    ] {
        assert!(parse_bundle(invalid.as_bytes()).is_err());
    }
    assert!(parse_bundle(&[0xff]).is_err());
    assert!(parse_bundle(&vec![b'x'; 1_048_577]).is_err());
    let oversized = format!(
        "{prefix}[[files]]\npath='config'\ncontent='{}'",
        "x".repeat(262_145)
    );
    assert!(parse_bundle(oversized.as_bytes()).is_err());
    let many = format!(
        "{prefix}{}",
        (0..65)
            .map(|i| format!("[[files]]\npath='file{i}'\ncontent=''\n"))
            .collect::<String>()
    );
    assert!(parse_bundle(many.as_bytes()).is_err());
}

#[test]
fn helper_plan_projects_only_hashes_and_counts_and_preserves_foreign() {
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    fs::write(root.path().join("foreign"), b"unchanged").unwrap();
    let command = setup(root.path(), &path);
    let value = managed_cli::review(&command).unwrap();
    assert_eq!(value["data"]["scope"], "private_managed_files");
    assert_eq!(value["data"]["applied"], false);
    assert_eq!(value["data"]["application_available"], true);
    assert_eq!(value["data"]["release_authenticity_verified"], false);
    assert_eq!(value["data"]["file_count"], 2);
    assert_eq!(value["data"]["plan_digest"].as_str().unwrap().len(), 64);
    assert!(!value.to_string().contains("DO_NOT_ECHO_CONTENT"));
    assert_eq!(managed_cli::review(&command).unwrap(), value);
    assert_eq!(fs::read(root.path().join("foreign")).unwrap(), b"unchanged");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    fs::write(root.path().join("config.toml"), b"DO_NOT_ECHO_CONTENT").unwrap();
    assert_eq!(managed_cli::review(&command).unwrap_err().code, "CONFLICT");
    assert_eq!(
        fs::read(root.path().join("config.toml")).unwrap(),
        b"DO_NOT_ECHO_CONTENT"
    );
}

#[test]
fn helper_protected_bundle_rejects_modes_links_and_unsafe_roots() {
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(managed_cli::review(&setup(root.path(), &path)).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = input.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(managed_cli::review(&setup(root.path(), &link)).is_err());
    let hard = input.path().join("hard");
    fs::hard_link(&path, &hard).unwrap();
    assert!(managed_cli::review(&setup(root.path(), &path)).is_err());
    fs::remove_file(hard).unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(managed_cli::review(&setup(root.path(), &path)).is_err());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn helper_inspection_and_rollback_upgrade_uninstall_are_only_plans() {
    use dutkit_core::lifecycle::{
        DesiredFile, LocalApproval, apply_plan, plan_setup, plan_upgrade,
    };
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    let plan = plan_setup(
        root.path(),
        vec![DesiredFile::new("config.toml", b"old".to_vec())],
        "old",
    )
    .unwrap();
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    let upgrade = match setup(root.path(), &path) {
        ManagedCommand::Setup(args) => ManagedCommand::Upgrade(args),
        _ => unreachable!(),
    };
    assert_eq!(
        managed_cli::review(&upgrade).unwrap()["data"]["operation"],
        "upgrade"
    );
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"old");
    let plan = plan_upgrade(
        root.path(),
        vec![DesiredFile::new("config.toml", b"new".to_vec())],
        "new",
    )
    .unwrap();
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    let operations: [fn(PlanArgs) -> ManagedCommand; 2] =
        [ManagedCommand::Rollback, ManagedCommand::Uninstall];
    for operation in operations {
        let command = operation(PlanArgs {
            target: RootArgs {
                root: root.path().to_owned(),
            },
            plan: true,
            apply: false,
        });
        assert_eq!(
            managed_cli::review(&command).unwrap()["data"]["applied"],
            false
        );
        assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"new");
        assert!(root.path().join(".dutkit-backup.json").exists());
    }
    let inspect = ManagedCommand::Inspect(RootArgs {
        root: root.path().to_owned(),
    });
    assert_eq!(
        managed_cli::review(&inspect).unwrap()["data"]["status"]["version"],
        "new"
    );
    let command = ManagedCommand::Recover(PlanArgs {
        target: RootArgs {
            root: root.path().to_owned(),
        },
        plan: true,
        apply: false,
    });
    assert!(managed_cli::review(&command).is_err());
    assert!(!root.path().join(".dutkit-pending.json").exists());
}

#[test]
fn helper_recovery_review_does_not_remove_the_marker() {
    let root = private_root();
    let marker = root.path().join(".dutkit-pending.json");
    fs::write(&marker, br#"{"schema":1,"changes":[]}"#).unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    let command = ManagedCommand::Recover(PlanArgs {
        target: RootArgs {
            root: root.path().to_owned(),
        },
        plan: true,
        apply: false,
    });
    let value = managed_cli::review(&command).unwrap();
    assert_eq!(value["data"]["operation"], "recover");
    assert_eq!(value["data"]["applied"], false);
    assert_eq!(fs::read(&marker).unwrap(), br#"{"schema":1,"changes":[]}"#);
}

#[tokio::test(flavor = "current_thread")]
async fn helper_async_entrypoint_is_read_only_and_requires_plan_flag() {
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    assert_eq!(managed_cli::run(&setup(root.path(), &path), true).await, 0);
    let mut args = match setup(root.path(), &path) {
        ManagedCommand::Setup(args) => args,
        _ => unreachable!(),
    };
    args.target.plan = false;
    assert_eq!(
        managed_cli::run(&ManagedCommand::Setup(args), true).await,
        2
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn apply_parser_requires_exactly_one_mode_and_rejects_argument_approval() {
    for mode in ["--plan", "--apply"] {
        assert!(
            HelperCli::try_parse_from([
                "test",
                "setup",
                "--root",
                "root",
                "--bundle",
                "bundle.toml",
                mode
            ])
            .is_ok()
        );
    }
    for operation in ["rollback", "uninstall", "recover"] {
        assert!(
            HelperCli::try_parse_from(["test", operation, "--root", "root", "--apply"]).is_ok()
        );
        assert!(
            HelperCli::try_parse_from(["test", operation, "--root", "root", "--apply", "--plan"])
                .is_err()
        );
    }
    assert!(HelperCli::try_parse_from(["test", "inspect", "--root", "root", "--apply"]).is_err());
    assert!(
        HelperCli::try_parse_from([
            "test",
            "setup",
            "--root",
            "root",
            "--bundle",
            "bundle.toml",
            "--apply",
            "--plan"
        ])
        .is_err()
    );
    for flag in ["--yes", "--approval", "--digest"] {
        assert!(
            HelperCli::try_parse_from([
                "test",
                "setup",
                "--root",
                "root",
                "--bundle",
                "bundle.toml",
                "--apply",
                flag,
                "secret"
            ])
            .is_err()
        );
    }
}

#[test]
fn apply_noninteractive_fails_before_any_managed_file_write() {
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "managed", "setup", "--apply", "--root"])
        .arg(root.path())
        .arg("--bundle")
        .arg(path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive confirmation"));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], "INTERACTIVE_REQUIRED");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

const MANAGED_TERMINAL_DRIVER: &str = r#"
import json, os, pty, re, select, subprocess, sys, termios, time
master, slave = pty.openpty()
process = None
try:
    settings = termios.tcgetattr(slave)
    settings[3] &= ~termios.ECHO
    termios.tcsetattr(slave, termios.TCSANOW, settings)
    process = subprocess.Popen([sys.argv[1], '--output', 'json', 'managed'] + json.loads(sys.argv[2]),
        stdin=slave, stderr=slave, stdout=subprocess.PIPE, close_fds=True)
    os.close(slave); slave = None
    terminal = b''
    deadline = time.monotonic() + 15
    while b'to approve, or anything else to reject:' not in terminal:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([master], [], [], max(0, remaining))[0]:
            raise RuntimeError('managed terminal prompt timed out')
        try: chunk = os.read(master, 8192)
        except OSError: raise RuntimeError('managed process exited before review prompt')
        if not chunk: raise RuntimeError('managed terminal closed before review prompt')
        terminal += chunk
        if len(terminal) > 262144: raise RuntimeError('managed review exceeded bound')
    preview = None
    for line in terminal.decode('utf-8').splitlines():
        try: value = json.loads(line)
        except json.JSONDecodeError: continue
        if isinstance(value, dict) and 'plan_digest' in value.get('data', {}): preview = value
    if preview is None: raise RuntimeError('exact JSON review was not displayed')
    digest = preview['data']['plan_digest'].encode('ascii')
    if re.fullmatch(rb'[0-9a-f]{64}', digest) is None: raise RuntimeError('invalid review digest')
    action = sys.argv[3]
    if action == 'stale':
        with open(os.path.join(preview['data']['root'], 'stale-foreign'), 'xb') as f: f.write(b'keep')
    if action == 'bundle_changed':
        args = json.loads(sys.argv[2])
        with open(args[args.index('--bundle') + 1], 'wb') as f:
            f.write(b"schema_version=1\nversion='changed'\n[[files]]\npath='config.toml'\ncontent='not-reviewed'\n")
    answer = digest
    if action == 'reject': answer = (b'1' if digest[:1] == b'0' else b'0') + digest[1:]
    if action == 'spaced': answer = b' ' + digest
    if action == 'long': answer = digest + b'x' * 200
    os.write(master, b'\x04' if action == 'eof' else answer + b'\n')
    stdout, _ = process.communicate(timeout=10)
    print(json.dumps({'exit': process.returncode, 'output': json.loads(stdout),
        'preview': preview, 'terminal': terminal.decode('utf-8')}))
finally:
    if process is not None and process.poll() is None: process.kill(); process.wait()
    if slave is not None: os.close(slave)
    os.close(master)
"#;

fn terminal_apply(
    root: &std::path::Path,
    operation: &str,
    bundle: Option<&std::path::Path>,
    action: &str,
) -> serde_json::Value {
    let mut args = vec![
        operation.to_owned(),
        "--apply".to_owned(),
        "--root".to_owned(),
        root.to_str().unwrap().to_owned(),
    ];
    if let Some(bundle) = bundle {
        args.extend(["--bundle".to_owned(), bundle.to_str().unwrap().to_owned()]);
    }
    let output = Command::new("python3")
        .args([
            "-c",
            MANAGED_TERMINAL_DRIVER,
            env!("CARGO_BIN_EXE_dutkit"),
            &serde_json::to_string(&args).unwrap(),
            action,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["preview"]["data"]["root"], root.to_str().unwrap());
    assert!(
        !value["terminal"]
            .as_str()
            .unwrap()
            .contains("DO_NOT_ECHO_CONTENT")
    );
    value
}

#[test]
fn apply_actual_pty_setup_upgrade_rollback_uninstall_preserves_foreign() {
    let parent = private_root();
    let root = parent.path().join("quoted-\"root\n");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.join("foreign"), b"keep").unwrap();
    let input = private_root();
    let path = bundle(input.path());
    let setup = terminal_apply(&root, "setup", Some(&path), "approve");
    assert_eq!(setup["exit"], 0);
    assert_eq!(setup["output"]["data"]["scope"], "private_managed_files");
    assert_eq!(setup["output"]["data"]["applied"], true);
    assert_eq!(
        setup["output"]["data"]["plan_digest"],
        setup["preview"]["data"]["plan_digest"]
    );
    assert_eq!(
        fs::read(root.join("config.toml")).unwrap(),
        b"DO_NOT_ECHO_CONTENT"
    );
    assert!(setup["terminal"].as_str().unwrap().contains("\\n"));
    let unchanged = fs::metadata(root.join("config.toml"))
        .unwrap()
        .modified()
        .unwrap();
    let repeated = terminal_apply(&root, "setup", Some(&path), "approve");
    assert_eq!(repeated["exit"], 0);
    assert_eq!(repeated["output"]["data"]["noop"], true);
    assert_eq!(
        fs::metadata(root.join("config.toml"))
            .unwrap()
            .modified()
            .unwrap(),
        unchanged
    );
    fs::write(
        &path,
        "schema_version=1\nversion='v2'\n[[files]]\npath='config.toml'\ncontent='updated'\n",
    )
    .unwrap();
    let upgrade = terminal_apply(&root, "upgrade", Some(&path), "approve");
    assert_eq!(upgrade["exit"], 0);
    assert_eq!(fs::read(root.join("config.toml")).unwrap(), b"updated");
    assert!(root.join(".dutkit-backup.json").exists());
    assert_eq!(
        terminal_apply(&root, "rollback", None, "approve")["exit"],
        0
    );
    assert_eq!(
        fs::read(root.join("config.toml")).unwrap(),
        b"DO_NOT_ECHO_CONTENT"
    );
    assert_eq!(
        terminal_apply(&root, "uninstall", None, "approve")["exit"],
        0
    );
    assert_eq!(fs::read(root.join("foreign")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
}

#[test]
fn actual_generated_topology_files_apply_only_inside_existing_private_subdirectories() {
    let input = private_root();
    let topology = input.path().join("topology.toml");
    fs::write(
        &topology,
        include_bytes!("../../../config/topology.example.toml"),
    )
    .unwrap();
    fs::set_permissions(&topology, fs::Permissions::from_mode(0o600)).unwrap();
    for host in ["compute", "bastion"] {
        let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
            .args(["--output", "json", "setup", "--topology"])
            .arg(&topology)
            .args(["--host", host, "--plan"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let files = plan["data"]["files"].as_array().unwrap();
        assert!(!files.is_empty());
        let root = private_root();
        let mut bundle = "schema_version=1\nversion='generated-v1'\n".to_owned();
        for file in files {
            let path = file["path"].as_str().unwrap();
            let contents = file["contents"].as_str().unwrap();
            assert!(contents.is_ascii());
            let parent = root
                .path()
                .join(std::path::Path::new(path).parent().unwrap());
            if !parent.exists() {
                fs::create_dir(&parent).unwrap();
                fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).unwrap();
            }
            bundle.push_str(&format!(
                "[[files]]\npath={}\ncontent={}\n",
                serde_json::json!(path),
                serde_json::json!(contents)
            ));
        }
        let bundle_path = input.path().join(format!("{host}-bundle.toml"));
        fs::write(&bundle_path, bundle).unwrap();
        fs::set_permissions(&bundle_path, fs::Permissions::from_mode(0o600)).unwrap();
        let foreign = root.path().join(if host == "compute" {
            "systemd/foreign.service"
        } else {
            "sshd/foreign.conf"
        });
        fs::write(&foreign, "foreign configuration, not adopted").unwrap();
        let applied = terminal_apply(root.path(), "setup", Some(&bundle_path), "approve");
        assert_eq!(applied["exit"], 0);
        for file in files {
            assert_eq!(
                fs::read_to_string(root.path().join(file["path"].as_str().unwrap())).unwrap(),
                file["contents"].as_str().unwrap()
            );
        }
        assert_eq!(
            terminal_apply(root.path(), "setup", Some(&bundle_path), "approve")["output"]["data"]["noop"],
            true
        );
        assert_eq!(
            terminal_apply(root.path(), "uninstall", None, "approve")["exit"],
            0
        );
        for file in files {
            assert!(!root.path().join(file["path"].as_str().unwrap()).exists());
        }
        assert_eq!(
            fs::read_to_string(&foreign).unwrap(),
            "foreign configuration, not adopted"
        );
        assert!(foreign.parent().unwrap().is_dir());
    }
}

#[test]
fn apply_actual_pty_wrong_digest_and_stale_review_never_create_owned_files() {
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    for action in ["reject", "spaced", "long", "eof"] {
        let value = terminal_apply(root.path(), "setup", Some(&path), action);
        assert_eq!(value["exit"], 7);
        assert_eq!(value["output"]["error"]["code"], "DECLINED");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
    let value = terminal_apply(root.path(), "setup", Some(&path), "stale");
    assert_eq!(value["output"]["error"]["code"], "STALE_PLAN");
    assert_ne!(value["exit"], 0);
    assert_eq!(
        fs::read(root.path().join("stale-foreign")).unwrap(),
        b"keep"
    );
    assert!(!root.path().join("config.toml").exists());
    assert!(!root.path().join(".dutkit-pending.json").exists());
}

#[test]
fn apply_actual_pty_uses_reviewed_bundle_and_recovers_pending_marker() {
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    let value = terminal_apply(root.path(), "setup", Some(&path), "bundle_changed");
    assert_eq!(value["exit"], 0);
    assert_eq!(
        value["preview"]["data"]["plan_digest"],
        value["output"]["data"]["plan_digest"]
    );
    assert_eq!(
        fs::read(root.path().join("config.toml")).unwrap(),
        b"DO_NOT_ECHO_CONTENT"
    );

    let interrupted = private_root();
    fs::write(interrupted.path().join("foreign"), b"keep").unwrap();
    let plan = dutkit_core::lifecycle::plan_setup(
        interrupted.path(),
        vec![dutkit_core::lifecycle::DesiredFile::new(
            "config.toml",
            b"unfinished".to_vec(),
        )],
        "v1",
    )
    .unwrap();
    let changes: Vec<_> = plan
        .review()
        .into_iter()
        .map(|file| {
            let bytes = plan.contents_after(&file.path).unwrap();
            serde_json::json!({"path": file.path, "before": null, "after": bytes})
        })
        .collect();
    let marker = interrupted.path().join(".dutkit-pending.json");
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({"schema":1,"changes":changes})).unwrap(),
    )
    .unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    // Simulate interruption after the exact planned new files were written but
    // before marker removal. These are task-owned test files, not a crash claim.
    for file in plan.review() {
        let target = interrupted.path().join(&file.path);
        fs::write(&target, plan.contents_after(&file.path).unwrap()).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let recovered = terminal_apply(interrupted.path(), "recover", None, "approve");
    assert_eq!(recovered["exit"], 0);
    assert_eq!(recovered["output"]["data"]["applied"], true);
    assert_eq!(fs::read_dir(interrupted.path()).unwrap().count(), 1);
    assert_eq!(
        fs::read(interrupted.path().join("foreign")).unwrap(),
        b"keep"
    );
}

#[test]
fn apply_requires_both_terminal_endpoints_not_just_one() {
    const DRIVER: &str = r#"
import json, os, pty, subprocess, sys
results = []
for which in ['stdin', 'stderr']:
    master, slave = pty.openpty()
    process = None
    try:
        process = subprocess.Popen([sys.argv[1], '--output', 'json', 'managed'] + json.loads(sys.argv[2]),
            stdin=slave if which == 'stdin' else subprocess.PIPE,
            stderr=slave if which == 'stderr' else subprocess.PIPE,
            stdout=subprocess.PIPE, close_fds=True)
        output, error = process.communicate(timeout=10)
        results.append({'exit': process.returncode, 'output': json.loads(output)})
    finally:
        if process is not None and process.poll() is None: process.kill(); process.wait()
        os.close(slave); os.close(master)
print(json.dumps(results))
"#;
    let root = private_root();
    let input = private_root();
    let path = bundle(input.path());
    let args = serde_json::json!(["setup", "--apply", "--root", root.path(), "--bundle", path]);
    let output = Command::new("python3")
        .args([
            "-c",
            DRIVER,
            env!("CARGO_BIN_EXE_dutkit"),
            &args.to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let values: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    for value in values.as_array().unwrap() {
        assert_eq!(value["exit"], 2);
        assert_eq!(value["output"]["error"]["code"], "INTERACTIVE_REQUIRED");
    }
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}
