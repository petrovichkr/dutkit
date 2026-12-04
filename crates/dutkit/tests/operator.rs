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
    target = ['--stand', 'main'] if sys.argv[4] == 'stand' else ['bench-board-01']
    process = subprocess.Popen([sys.argv[1], '--output', 'json', 'operator', 'reconcile',
        *target, '--socket', sys.argv[2]], stdin=slave, stderr=slave,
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
    pattern = (rb'reconcile stand main epoch [0-9]+ revision [0-9]+'
               if sys.argv[4] == 'stand' else rb'reconcile bench-board-01 revision [0-9]+')
    match = re.search(pattern, terminal)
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
    exercise_operator_cli(false).await;
}

#[tokio::test]
async fn actual_cli_terminal_stand_recovery_reviews_and_retires_prior_lease() {
    exercise_operator_cli(true).await;
}

async fn exercise_operator_cli(stand: bool) {
    use dutkit_core::{
        clock::MonotonicClock,
        config::Config,
        gateway::{AccessContext, GatewayCore},
        policy::Role,
        resources::{DeviceCatalog, DeviceIdentity, ObservationState},
        storage::{JournalContext, SafetyJournal, StandLeaseState},
    };
    use dutkit_protocol::{Id, TtlSeconds};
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
    let legacy = include_str!("../../../config/lab.example.toml");
    let config = if stand {
        Config::parse(&format!(
            "{}\n[[stands]]\nid = \"main\"\nphysical_resource_groups = [\"bench-board-01\", \"bench-usb-01\"]\nuart_stream_principals = [\"alice\"]\n",
            legacy.replace("schema_version = 1", "schema_version = 2").replace(
                "\"read_logs\", \"approved_test_exchange\"",
                "\"read_logs\", \"approved_test_exchange\", \"uart_stream\""
            )
        ))
        .unwrap()
    } else {
        Config::parse(legacy).unwrap()
    };
    let catalog = || DeviceCatalog::from_config(&config);
    let path = dir.path().join("runtime.sqlite");
    let alice = AccessContext::new(id("alice"), Role::Tester, id("before-crash"));
    let prior_lease = if stand {
        let mut core =
            GatewayCore::open_stand(&path, catalog(), MonotonicClock::default()).unwrap();
        for device in catalog().devices() {
            core.observe(
                device.id().as_str(),
                ObservationState::Ready {
                    identity: DeviceIdentity::try_from(device.id().as_str().to_owned()).unwrap(),
                },
            )
            .unwrap();
        }
        let lease = core
            .stand_acquire(&alice, &id("main"), TtlSeconds::default())
            .unwrap();
        let permit = core
            .stand_channel_opening(&alice, &lease.lease_id, &id("bench-uart-01"))
            .unwrap();
        core.stand_channel_opened(&alice, &permit).unwrap();
        Some(lease.lease_id)
    } else {
        let mut journal = SafetyJournal::open(&path, catalog()).unwrap();
        let ctx = JournalContext::new(id("alice"), id("before-crash"));
        let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
        journal.record_started(&ctx, job.id.as_str()).unwrap();
        None
    };
    let worker = MockWorker::start(
        path.clone(),
        catalog(),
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
                    if stand { "stand" } else { "group" },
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
        if let Some(lease) = &prior_lease {
            if action == "approve" {
                assert_eq!(output["output"]["data"]["lease_id"], lease.as_str());
            }
        } else {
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
    }
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    worker.shutdown().await.unwrap();
    if let Some(lease) = prior_lease {
        let mut core =
            GatewayCore::open_stand(&path, catalog(), MonotonicClock::default()).unwrap();
        assert_eq!(
            core.stand_get(&alice, &lease).unwrap().state,
            StandLeaseState::Restarted
        );
    }
}
