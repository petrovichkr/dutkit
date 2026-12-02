#![cfg(target_os = "linux")]
use std::process::Command;

#[test]
fn operator_recovery_help_and_noninteractive_confirmation_fail_closed() {
    let help = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["operator", "reconcile", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--socket"));
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args([
            "operator",
            "reconcile",
            "bench-board-01",
            "--socket",
            "/no-such-private/operator.sock",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive confirmation"));
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args([
            "operator",
            "reconcile",
            "bench-board-01",
            "--socket",
            "/no-such-private/operator.sock",
            "--yes",
            "SECRET-ARGUMENT",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("SECRET-ARGUMENT"));
}

const TERMINAL_DRIVER: &str = r#"
import json, os, pty, re, select, subprocess, sys, time
master, slave = pty.openpty()
process = None
try:
    process = subprocess.Popen([sys.argv[1], '--output', 'json', 'operator', 'reconcile',
        'bench-board-01', '--socket', sys.argv[2]], stdin=slave, stderr=slave,
        stdout=subprocess.PIPE, close_fds=True)
    os.close(slave); slave = None
    terminal = b''
    deadline = time.monotonic() + 15
    while b'to approve, or anything else to reject:' not in terminal:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([master], [], [], max(0, remaining))[0]:
            raise RuntimeError('operator terminal prompt timed out')
        terminal += os.read(master, 4096)
        if len(terminal) > 16384:
            raise RuntimeError('operator terminal output exceeded bound')
    match = re.search(rb'reconcile bench-board-01 revision [0-9]+', terminal)
    if not match:
        raise RuntimeError('exact plan was not displayed')
    os.write(master, (match.group(0) if sys.argv[3] == 'approve' else b'no') + b'\n')
    stdout, _ = process.communicate(timeout=10)
    print(json.dumps({'exit': process.returncode, 'output': json.loads(stdout)}))
finally:
    if process is not None and process.poll() is None:
        process.kill(); process.wait()
    if slave is not None: os.close(slave)
    os.close(master)
"#;

#[tokio::test]
async fn actual_cli_terminal_reject_then_approve_uses_real_peer_authenticated_socket() {
    use dutkit_core::{
        clock::MonotonicClock,
        config::Config,
        resources::DeviceCatalog,
        storage::{JournalContext, SafetyJournal},
    };
    use dutkit_protocol::Id;
    use dutkitd::{
        operator_socket::OperatorSocket,
        worker::{MockDevice, MockWorker},
    };
    use serde_json::{Value, json};
    use std::{fs, os::unix::fs::PermissionsExt};
    fn id(s: &str) -> Id {
        Id::try_from(s.to_owned()).unwrap()
    }
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let config = Config::parse(include_str!("../../../config/lab.example.toml")).unwrap();
    let catalog = DeviceCatalog::from_config(&config);
    let mut journal = SafetyJournal::open(
        &dir.path().join("runtime.sqlite"),
        DeviceCatalog::from_config(&config),
    )
    .unwrap();
    let ctx = JournalContext::new(id("alice"), id("before-crash"));
    let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
    journal.record_started(&ctx, job.id.as_str()).unwrap();
    drop(journal);
    let worker = MockWorker::start(
        dir.path().join("runtime.sqlite"),
        catalog,
        MonotonicClock::default(),
        vec![
            MockDevice::new(id("bench-uart-01"), "uart".into(), vec![]),
            MockDevice::new(id("bench-probe-01"), "probe".into(), vec![]),
            MockDevice::new(id("bench-usb-01"), "usb".into(), vec![]),
        ],
        16,
    )
    .await
    .unwrap();
    // /proc/self metadata is the current process's kernel UID, not request data.
    use std::os::unix::fs::MetadataExt;
    let uid = fs::metadata("/proc/self").unwrap().uid();
    let policy = dir.path().join("operators.json");
    fs::write(
        &policy,
        serde_json::to_vec(&json!({"schema_version":1,"operator_uids":[uid]})).unwrap(),
    )
    .unwrap();
    fs::set_permissions(&policy, fs::Permissions::from_mode(0o600)).unwrap();
    let server = OperatorSocket::bind(dir.path(), &policy, worker.control())
        .await
        .unwrap();
    let (stop, wait) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(server.run(async {
        let _ = wait.await;
    }));
    for action in ["reject", "approve"] {
        let socket = dir.path().join("operator.sock");
        let output = tokio::task::spawn_blocking(move || {
            Command::new("python3")
                .args([
                    "-c",
                    TERMINAL_DRIVER,
                    env!("CARGO_BIN_EXE_dutkit"),
                    socket.to_str().unwrap(),
                    action,
                ])
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let output: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output["exit"], if action == "approve" { 0 } else { 7 });
        assert_eq!(output["output"]["ok"], action == "approve");
        assert_eq!(
            worker
                .control()
                .blocked_group(id("bench-board-01"))
                .await
                .unwrap()
                .is_some(),
            action == "reject"
        );
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    worker.shutdown().await.unwrap();
}
