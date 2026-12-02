use crate::{
    auth_file::{BearerRole, CredentialFile},
    startup::{PreparedGateway, StartupPaths},
    worker::dispatch::{Stage, TestHook},
};
use dutkit_protocol::{AcquireRequest, Id, ReadLogsRequest, TestExchangeRequest};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};

fn id(s: &str) -> Id { Id::try_from(s.to_owned()).unwrap() }

fn replace(path: &Path, bytes: &[u8]) {
    let temp = path.with_extension("replacement");
    fs::write(&temp, bytes).unwrap();
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o600)).unwrap();
    fs::rename(temp, path).unwrap();
}

struct Fixture {
    _dir: tempfile::TempDir,
    paths: StartupPaths,
    file: CredentialFile,
    bearer: crate::auth_file::IssuedBearer,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = StartupPaths {
            config: dir.path().join("lab.toml"), runtime_dir: dir.path().join("runtime"),
            credentials: dir.path().join("credentials.json"), fixtures: dir.path().join("fixtures.json"),
        };
        fs::create_dir(&paths.runtime_dir).unwrap();
        fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
        replace(&paths.config, include_bytes!("../../../../../config/lab.example.toml"));
        replace(&paths.fixtures, br#"{"schema_version":1,"devices":[{"device_id":"bench-uart-01","identity":"uart","bytes":[],"log_source":"mock-uart-ticks-v1","test_profiles":["mock-loopback-v1"]}]}"#);
        let mut file = CredentialFile::default();
        let bearer = file.issue(id("personal"), id("alice"), BearerRole::Tester).unwrap();
        replace(&paths.credentials, &file.to_json().unwrap());
        Self { _dir: dir, paths, file, bearer }
    }
    async fn start(&self) -> PreparedGateway { PreparedGateway::prepare(&self.paths, Some(0)).await.unwrap() }
}

#[tokio::test]
async fn production_idle_collector_observes_atomic_file_revocation_without_http_or_explicit_reload() {
    let mut fixture = Fixture::new();
    let gateway = fixture.start().await;
    let token = gateway.credentials.resolver().resolve(fixture.bearer.expose_secret()).unwrap();
    let client = gateway.client_factory().unwrap().bind(token).unwrap();
    let control = gateway.worker.control();
    let lease = client.acquire(id("acquire"), AcquireRequest {
        device_id: id("bench-uart-01"), ttl_seconds: Default::default(),
    }).await.unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(control.collection_attempts(id("bench-uart-01")).await.unwrap() >= 1);
    fixture.file.revoke(&id("personal")).unwrap();
    replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
    // Neither provider.reload(), HTTP admission nor a logs request may help.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if gateway.credentials.resolver().resolve(fixture.bearer.expose_secret()).is_err() { break; }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.expect("idle timer must reload revoked credential file");
    let stopped = control.collection_attempts(id("bench-uart-01")).await.unwrap();
    tokio::time::sleep(Duration::from_millis(220)).await;
    assert_eq!(control.collection_attempts(id("bench-uart-01")).await.unwrap(), stopped);
    assert!(client.read_logs(id("denied"), ReadLogsRequest {
        device_id: id("bench-uart-01"), lease_id: lease.lease_id, cursor: None, limit_bytes: Default::default(),
    }).await.is_err());
    gateway.shutdown().await.unwrap();
}

#[tokio::test]
async fn queued_exchange_reloads_atomic_file_revocation_before_execution_without_http() {
    let mut fixture = Fixture::new();
    let gateway = fixture.start().await;
    let token = gateway.credentials.resolver().resolve(fixture.bearer.expose_secret()).unwrap();
    let client = gateway.client_factory().unwrap().bind(token).unwrap();
    let lease = client.acquire(id("acquire"), AcquireRequest {
        device_id: id("bench-uart-01"), ttl_seconds: Default::default(),
    }).await.unwrap();
    let (entered, receive) = tokio::sync::oneshot::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    gateway.worker.control().install_hook(TestHook::Pause {
        stage: Stage::ExchangeQueued, entered, resume: wait,
    }).await.unwrap();
    let job = client.test_exchange(id("submit"), TestExchangeRequest {
        device_id: id("bench-uart-01"), lease_id: lease.lease_id,
        test_profile_id: id("mock-loopback-v1"), timeout_ms: Default::default(), idempotency_key: id("key"),
    }).await.unwrap();
    receive.await.unwrap();
    fixture.file.revoke(&id("personal")).unwrap();
    replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
    resume.send(()).unwrap();
    let report = gateway.shutdown().await.unwrap();
    assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
    let db = rusqlite::Connection::open(fixture.paths.runtime_dir.join("runtime.sqlite")).unwrap();
    let state: String = db.query_row("SELECT state FROM jobs WHERE id=?1", [job.id.as_str()], |r| r.get(0)).unwrap();
    assert_eq!(state, "canceled");
}
