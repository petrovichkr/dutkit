#![cfg(target_os = "linux")]
use dutkit_core::{
    clock::MonotonicClock,
    config::Config,
    resources::DeviceCatalog,
    storage::{AuditAction, JournalContext, SafetyJournal},
};
use dutkit_protocol::Id;
use dutkitd::{
    operator_socket::OperatorSocket,
    worker::{MockDevice, MockWorker},
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::oneshot,
};

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}
fn catalog() -> DeviceCatalog {
    DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    )
}
fn policy(path: &Path, uids: &[u32]) {
    fs::write(
        path,
        serde_json::to_vec(&json!({"schema_version":1,"operator_uids":uids})).unwrap(),
    )
    .unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
async fn request(stream: &mut BufReader<UnixStream>, value: Value) -> Value {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    stream.get_mut().write_all(&bytes).await.unwrap();
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_line(&mut line))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}
struct Setup {
    dir: tempfile::TempDir,
    database: PathBuf,
    policy: PathBuf,
    worker: MockWorker,
}
impl Setup {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let database = dir.path().join("runtime.sqlite");
        let mut journal = SafetyJournal::open(&database, catalog()).unwrap();
        let ctx = JournalContext::new(id("alice"), id("before-crash"));
        let job = journal.record_queued(&ctx, "bench-uart-01").unwrap();
        journal.record_started(&ctx, job.id.as_str()).unwrap();
        drop(journal);
        let worker = MockWorker::start(
            database.clone(),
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
        let policy_path = dir.path().join("operators.json");
        policy(&policy_path, &[rustix::process::geteuid().as_raw()]);
        Self {
            dir,
            database,
            policy: policy_path,
            worker,
        }
    }
}

#[tokio::test]
async fn peer_uid_exact_plan_confirmation_and_replay_are_enforced_and_audited() {
    let setup = Setup::new().await;
    let socket = OperatorSocket::bind(setup.dir.path(), &setup.policy, setup.worker.control())
        .await
        .unwrap();
    let path = setup.dir.path().join("operator.sock");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let (stop, wait) = oneshot::channel();
    let task = tokio::spawn(socket.run(async {
        let _ = wait.await;
    }));
    let mut stream = BufReader::new(UnixStream::connect(&path).await.unwrap());
    let plan = request(
        &mut stream,
        json!({"command":"prepare","group_id":"bench-board-01"}),
    )
    .await;
    assert_eq!(plan["ok"], true);
    assert_eq!(plan["data"]["group_id"], "bench-board-01");
    let foreign = request(&mut stream, json!({"command":"confirm","plan_id":plan["data"]["plan_id"], "confirmation":"yes", "uid":0})).await;
    assert_eq!(foreign["error"]["code"], "INVALID_ARGUMENT");
    let confirmation = json!({"command":"confirm","plan_id":plan["data"]["plan_id"], "confirmation":plan["data"]["confirmation"]});
    let wrong = request(
        &mut stream,
        json!({"command":"confirm","plan_id":plan["data"]["plan_id"], "confirmation":"yes"}),
    )
    .await;
    assert_eq!(wrong["error"]["code"], "INVALID_ARGUMENT");
    // A wrong explicit confirmation consumes the old plan; prepare again.
    let plan = request(
        &mut stream,
        json!({"command":"prepare","group_id":"bench-board-01"}),
    )
    .await;
    let confirm = json!({"command":"confirm","plan_id":plan["data"]["plan_id"], "confirmation":plan["data"]["confirmation"]});
    assert_eq!(request(&mut stream, confirm.clone()).await["ok"], true);
    assert_eq!(request(&mut stream, confirm).await["ok"], false);
    assert_eq!(request(&mut stream, confirmation).await["ok"], false);
    assert!(
        setup
            .worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_none()
    );
    drop(stream);
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    assert!(!path.exists());
    setup.worker.shutdown().await.unwrap();
    let journal = SafetyJournal::open(&setup.database, catalog()).unwrap();
    let audit = journal.audit_events().unwrap();
    let recovered: Vec<_> = audit
        .iter()
        .filter(|e| e.action == AuditAction::Recovered && e.principal_id.is_some())
        .collect();
    assert_eq!(recovered.len(), 1);
    assert_eq!(
        recovered[0].principal_id,
        Some(id(&format!(
            "unix-uid-{}",
            rustix::process::geteuid().as_raw()
        )))
    );
}

#[tokio::test]
async fn open_connection_observes_policy_revocation_and_malformed_reload_without_implicit_uid() {
    let setup = Setup::new().await;
    let socket = OperatorSocket::bind(setup.dir.path(), &setup.policy, setup.worker.control())
        .await
        .unwrap();
    let (stop, wait) = oneshot::channel();
    let task = tokio::spawn(socket.run(async {
        let _ = wait.await;
    }));
    let mut stream = BufReader::new(
        UnixStream::connect(setup.dir.path().join("operator.sock"))
            .await
            .unwrap(),
    );
    let prepare = json!({"command":"prepare","group_id":"bench-board-01"});
    let plan = request(&mut stream, prepare.clone()).await;
    policy(&setup.policy, &[]);
    let confirm = json!({"command":"confirm","plan_id":plan["data"]["plan_id"], "confirmation":plan["data"]["confirmation"]});
    assert_eq!(
        request(&mut stream, confirm.clone()).await["error"]["code"],
        "FORBIDDEN"
    );
    assert_eq!(
        request(&mut stream, prepare.clone()).await["error"]["code"],
        "FORBIDDEN"
    );
    fs::write(&setup.policy, b"invalid secret policy").unwrap();
    assert_eq!(request(&mut stream, prepare.clone()).await["ok"], false);
    policy(&setup.policy, &[rustix::process::geteuid().as_raw()]);
    // No old plan may revive after policy removal and restoration.
    assert_eq!(request(&mut stream, confirm).await["ok"], false);
    assert_eq!(request(&mut stream, prepare).await["ok"], true);
    assert!(
        setup
            .worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_some()
    );
    drop(stream);
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    setup.worker.shutdown().await.unwrap();
}

#[tokio::test]
async fn existing_socket_or_foreign_file_is_never_replaced_or_deleted() {
    let setup = Setup::new().await;
    let path = setup.dir.path().join("operator.sock");
    fs::write(&path, b"foreign").unwrap();
    assert!(
        OperatorSocket::bind(setup.dir.path(), &setup.policy, setup.worker.control())
            .await
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), b"foreign");
    setup.worker.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_frames_and_connection_saturation_close_without_applying_a_plan() {
    use tokio::io::AsyncReadExt;
    let setup = Setup::new().await;
    let socket = OperatorSocket::bind(setup.dir.path(), &setup.policy, setup.worker.control())
        .await
        .unwrap();
    let path = setup.dir.path().join("operator.sock");
    let (stop, wait) = oneshot::channel();
    let task = tokio::spawn(socket.run(async {
        let _ = wait.await;
    }));
    let mut large = UnixStream::connect(&path).await.unwrap();
    large.write_all(&vec![b'x'; 4097]).await.unwrap();
    let mut byte = [0];
    let closed = tokio::time::timeout(Duration::from_secs(5), large.read(&mut byte))
        .await
        .unwrap();
    assert!(matches!(closed, Ok(0) | Err(_)));
    drop(large);
    let mut held = Vec::new();
    for _ in 0..16 {
        let mut connection = BufReader::new(UnixStream::connect(&path).await.unwrap());
        assert_eq!(
            request(
                &mut connection,
                json!({"command":"prepare","group_id":"bench-board-01"})
            )
            .await["ok"],
            true
        );
        held.push(connection);
    }
    let mut extra = UnixStream::connect(&path).await.unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(5), extra.read(&mut byte))
        .await
        .unwrap();
    assert!(matches!(closed, Ok(0) | Err(_)));
    assert!(
        setup
            .worker
            .control()
            .blocked_group(id("bench-board-01"))
            .await
            .unwrap()
            .is_some()
    );
    drop(extra);
    drop(held);
    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
    setup.worker.shutdown().await.unwrap();
}

#[tokio::test]
async fn shutdown_preserves_a_replaced_foreign_endpoint_path() {
    let setup = Setup::new().await;
    let socket = OperatorSocket::bind(setup.dir.path(), &setup.policy, setup.worker.control())
        .await
        .unwrap();
    let path = setup.dir.path().join("operator.sock");
    // Replace only this test's known owned socket pathname, never a host socket.
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"foreign replacement").unwrap();
    socket.run(async {}).await.unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"foreign replacement");
    setup.worker.shutdown().await.unwrap();
}
