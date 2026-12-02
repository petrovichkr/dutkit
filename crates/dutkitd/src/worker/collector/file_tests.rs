use super::Authority;
use crate::auth_file::FileCredentialProvider;
use crate::worker::{
    MockDevice, MockLogSource,
    dispatch::{State, validate_devices},
};
use crate::{
    auth_file::{BearerRole, CredentialFile},
    startup::{PreparedGateway, StartupPaths},
    worker::dispatch::{Stage, TestHook},
};
use dutkit_core::{clock::ManualClock, config::Config, resources::DeviceCatalog};
use dutkit_protocol::{AcquireRequest, Id, ReadLogsRequest, TestExchangeRequest};
use std::sync::Arc;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}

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
            config: dir.path().join("lab.toml"),
            runtime_dir: dir.path().join("runtime"),
            credentials: dir.path().join("credentials.json"),
            fixtures: dir.path().join("fixtures.json"),
        };
        fs::create_dir(&paths.runtime_dir).unwrap();
        fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
        replace(
            &paths.config,
            include_bytes!("../../../../../config/lab.example.toml"),
        );
        replace(&paths.fixtures, br#"{"schema_version":1,"devices":[{"device_id":"bench-uart-01","identity":"uart","bytes":[],"log_source":"mock-uart-ticks-v1","test_profiles":["mock-loopback-v1"]}]}"#);
        let mut file = CredentialFile::default();
        let bearer = file
            .issue(id("personal"), id("alice"), BearerRole::Tester)
            .unwrap();
        replace(&paths.credentials, &file.to_json().unwrap());
        Self {
            _dir: dir,
            paths,
            file,
            bearer,
        }
    }
    async fn start(&self) -> PreparedGateway {
        PreparedGateway::prepare(&self.paths, Some(0))
            .await
            .unwrap()
    }
    fn disable_source(&self) {
        replace(&self.paths.fixtures, br#"{"schema_version":1,"devices":[{"device_id":"bench-uart-01","identity":"uart","bytes":[],"test_profiles":["mock-loopback-v1"]}]}"#);
    }
}

#[tokio::test]
async fn production_idle_collector_observes_atomic_file_revocation_without_http_or_explicit_reload()
{
    let mut fixture = Fixture::new();
    let gateway = fixture.start().await;
    let token = gateway
        .credentials
        .resolver()
        .resolve(fixture.bearer.expose_secret())
        .unwrap();
    let client = gateway.client_factory().unwrap().bind(token).unwrap();
    let control = gateway.worker.control();
    let lease = client
        .acquire(
            id("acquire"),
            AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(
        control
            .collection_attempts(id("bench-uart-01"))
            .await
            .unwrap()
            >= 1
    );
    fixture.file.revoke(&id("personal")).unwrap();
    replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
    // Neither provider.reload(), HTTP admission nor a logs request may help.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if gateway
                .credentials
                .resolver()
                .resolve(fixture.bearer.expose_secret())
                .is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("idle timer must reload revoked credential file");
    let stopped = control
        .collection_attempts(id("bench-uart-01"))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(220)).await;
    assert_eq!(
        control
            .collection_attempts(id("bench-uart-01"))
            .await
            .unwrap(),
        stopped
    );
    assert!(
        client
            .read_logs(
                id("denied"),
                ReadLogsRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease.lease_id,
                    cursor: None,
                    limit_bytes: Default::default(),
                }
            )
            .await
            .is_err()
    );
    gateway.shutdown().await.unwrap();
}

#[tokio::test]
async fn queued_exchange_reloads_file_revocation_role_change_and_failures_without_http() {
    for change in ["revoke", "role", "missing", "malformed"] {
        let mut fixture = Fixture::new();
        fixture.disable_source(); // Only pending execution, not a timer, can reload.
        let gateway = fixture.start().await;
        let token = gateway
            .credentials
            .resolver()
            .resolve(fixture.bearer.expose_secret())
            .unwrap();
        let client = gateway.client_factory().unwrap().bind(token).unwrap();
        let lease = client
            .acquire(
                id("acquire"),
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: Default::default(),
                },
            )
            .await
            .unwrap();
        let (entered, receive) = tokio::sync::oneshot::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        gateway
            .worker
            .control()
            .install_hook(TestHook::Pause {
                stage: Stage::ExchangeQueued,
                entered,
                resume: wait,
            })
            .await
            .unwrap();
        let job = client
            .test_exchange(
                id("submit"),
                TestExchangeRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease.lease_id,
                    test_profile_id: id("mock-loopback-v1"),
                    timeout_ms: Default::default(),
                    idempotency_key: id("key"),
                },
            )
            .await
            .unwrap();
        receive.await.unwrap();
        match change {
            "role" => {
                fixture.file.credentials[0].role = BearerRole::Observer;
                replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
            }
            "missing" => fs::remove_file(&fixture.paths.credentials).unwrap(),
            "malformed" => replace(
                &fixture.paths.credentials,
                b"invalid private credential file",
            ),
            _ => {
                fixture.file.revoke(&id("personal")).unwrap();
                replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
            }
        }
        resume.send(()).unwrap();
        let report = gateway.shutdown().await.unwrap();
        assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
        let db =
            rusqlite::Connection::open(fixture.paths.runtime_dir.join("runtime.sqlite")).unwrap();
        let state: String = db
            .query_row(
                "SELECT state FROM jobs WHERE id=?1",
                [job.id.as_str()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(state, "canceled");
    }
}

#[tokio::test]
async fn authenticated_mailbox_turn_reloads_after_admission_before_creating_a_read_job() {
    let mut fixture = Fixture::new();
    fixture.disable_source();
    let gateway = fixture.start().await;
    let credential = gateway
        .credentials
        .resolver()
        .resolve(fixture.bearer.expose_secret())
        .unwrap();
    let client = gateway.client_factory().unwrap().bind(credential).unwrap();
    let lease = client
        .acquire(
            id("acquire"),
            AcquireRequest {
                device_id: id("bench-uart-01"),
                ttl_seconds: Default::default(),
            },
        )
        .await
        .unwrap();
    let (entered, receive) = tokio::sync::oneshot::channel();
    let (resume, wait) = std::sync::mpsc::channel();
    gateway
        .worker
        .control()
        .install_hook(TestHook::Pause {
            stage: Stage::ExchangeQueued,
            entered,
            resume: wait,
        })
        .await
        .unwrap();
    client
        .test_exchange(
            id("submit"),
            TestExchangeRequest {
                device_id: id("bench-uart-01"),
                lease_id: lease.lease_id.clone(),
                test_profile_id: id("mock-loopback-v1"),
                timeout_ms: Default::default(),
                idempotency_key: id("key"),
            },
        )
        .await
        .unwrap();
    receive.await.unwrap();
    let pending = client
        .submit_read(
            id("already-admitted"),
            crate::worker::FixtureReadRequest {
                device_id: id("bench-uart-01"),
                lease_id: lease.lease_id,
                limit: Default::default(),
            },
        )
        .unwrap();
    fixture.file.revoke(&id("personal")).unwrap();
    replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
    resume.send(()).unwrap();
    assert!(pending.receive().await.is_err());
    let report = gateway.shutdown().await.unwrap();
    assert_eq!(report.read_attempts["bench-uart-01"], 0);
    assert_eq!(report.exchange_attempts["bench-uart-01"], 0);
    let db = rusqlite::Connection::open(fixture.paths.runtime_dir.join("runtime.sqlite")).unwrap();
    let jobs: u64 = db
        .query_row("SELECT count(*) FROM jobs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(jobs, 1); // only the queued exchange; no read-job side effect
}

fn file_state(fixture: &Fixture) -> (State<ManualClock>, Arc<FileCredentialProvider>) {
    let provider = Arc::new(FileCredentialProvider::load(&fixture.paths.credentials).unwrap());
    let config = Config::parse(include_str!("../../../../../config/lab.example.toml")).unwrap();
    let catalog = DeviceCatalog::from_config(&config);
    let entries = validate_devices(
        &catalog,
        vec![
            MockDevice::new(id("bench-uart-01"), "uart".into(), vec![])
                .with_log_source(Some(MockLogSource::MockUartTicksV1)),
        ],
    )
    .unwrap();
    let mut state = State::open(
        fixture.paths.runtime_dir.join("runtime.sqlite"),
        catalog,
        ManualClock::default(),
        entries,
        8,
    )
    .unwrap();
    state.file_credentials = Some(provider.clone());
    (state, provider)
}

#[test]
fn malformed_missing_and_role_changed_files_purge_history_and_restoration_cannot_resume_source() {
    for failure in ["missing", "malformed", "role", "revoke"] {
        let mut fixture = Fixture::new();
        let original = fixture.file.to_json().unwrap();
        let (mut state, provider) = file_state(&fixture);
        let auth = provider.authenticator();
        let credential = provider
            .resolver()
            .resolve(fixture.bearer.expose_secret())
            .unwrap();
        let ticket = auth.ticket(&credential, id("acquire")).unwrap();
        let lease = auth
            .dispatch(&ticket, |ctx| {
                state.acquire_logs(
                    ctx,
                    AcquireRequest {
                        device_id: id("bench-uart-01"),
                        ttl_seconds: Default::default(),
                    },
                    Authority::Authenticated(ticket.clone()),
                )
            })
            .unwrap()
            .unwrap()
            .lease_id;
        let due = state.next_collection_deadline().unwrap();
        state.collect_due(Some(&auth), due);
        assert_eq!(state.entries["bench-uart-01"].collection_attempts, 1);
        match failure {
            "missing" => fs::remove_file(&fixture.paths.credentials).unwrap(),
            "malformed" => replace(
                &fixture.paths.credentials,
                b"malformed private credential data",
            ),
            "role" => {
                fixture.file.credentials[0].role = BearerRole::Observer;
                replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
            }
            _ => {
                fixture.file.revoke(&id("personal")).unwrap();
                replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
            }
        }
        // Only the collector turn may reload the external edit.
        state.collect_due(Some(&auth), state.next_collection_deadline().unwrap());
        assert_eq!(
            state.entries["bench-uart-01"].collection_attempts, 1,
            "{failure}"
        );
        assert!(
            state.entries["bench-uart-01"].history.is_none(),
            "{failure}"
        );
        assert!(state.next_collection_deadline().is_none());
        assert!(auth.dispatch(&ticket, |_| ()).is_err());
        replace(&fixture.paths.credentials, &original);
        // Model a later legitimate HTTP admission after restoration. It may
        // reactivate the provider, but never the stopped old acquisition.
        provider.reload().unwrap();
        let fresh = provider
            .resolver()
            .resolve(fixture.bearer.expose_secret())
            .unwrap();
        let fresh_ticket = auth.ticket(&fresh, id("renew")).unwrap();
        auth.dispatch(&fresh_ticket, |ctx| {
            state.core.renew(ctx, &lease, Default::default())
        })
        .unwrap()
        .unwrap();
        state.collect_due(Some(&auth), due + Duration::from_secs(10));
        assert_eq!(state.entries["bench-uart-01"].collection_attempts, 1);
        assert!(
            auth.dispatch(&fresh_ticket, |ctx| state.read_logs(
                ctx,
                ReadLogsRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease,
                    cursor: None,
                    limit_bytes: Default::default(),
                }
            ))
            .unwrap()
            .is_err()
        );
    }
}

#[test]
fn unchanged_atomically_replaced_file_keeps_credential_generation_retention_and_cursor() {
    let fixture = Fixture::new();
    let (mut state, provider) = file_state(&fixture);
    let auth = provider.authenticator();
    let credential = provider
        .resolver()
        .resolve(fixture.bearer.expose_secret())
        .unwrap();
    let ticket = auth.ticket(&credential, id("acquire")).unwrap();
    let lease = auth
        .dispatch(&ticket, |ctx| {
            state.acquire_logs(
                ctx,
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: Default::default(),
                },
                Authority::Authenticated(ticket.clone()),
            )
        })
        .unwrap()
        .unwrap()
        .lease_id;
    state.collect_due(Some(&auth), state.next_collection_deadline().unwrap());
    let request = ReadLogsRequest {
        device_id: id("bench-uart-01"),
        lease_id: lease,
        cursor: None,
        limit_bytes: Default::default(),
    };
    let first = auth
        .dispatch(&ticket, |ctx| state.read_logs(ctx, request.clone()))
        .unwrap()
        .unwrap();
    replace(&fixture.paths.credentials, &fixture.file.to_json().unwrap());
    state.collect_due(Some(&auth), state.next_collection_deadline().unwrap());
    let mut tail_request = request;
    tail_request.cursor = Some(first.next_cursor);
    let tail = auth
        .dispatch(&ticket, |ctx| state.read_logs(ctx, tail_request))
        .unwrap()
        .unwrap();
    assert_eq!(tail.data_base64, "AP9UCg==");
    assert_eq!(state.entries["bench-uart-01"].collection_attempts, 2);
    assert!(state.next_collection_deadline().is_some());
}
