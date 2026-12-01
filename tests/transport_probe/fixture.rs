use super::surface::{DispatchPause, ProbeState, id, router};
use dutkit_core::{clock::ManualClock, config::Config, policy::Role, resources::DeviceCatalog};
use dutkit_protocol::{AcquireRequest, Id, ReadLimit, TtlSeconds};
use dutkitd::{
    auth::{Credential, CredentialAuthority},
    worker::{FixtureReadRequest, MockDevice, MockWorker},
};
use reqwest::{Method, RequestBuilder};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{
        CallToolRequestParams, ClientConfig, ProtocolVersion, ReadResourceResult, ResourceContents,
    },
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tempfile::TempDir;
use tokio::{sync::oneshot, task::JoinHandle};

pub(super) type SdkClient = RunningService<RoleClient, ClientConfig>;

pub(super) struct Fixture {
    worker: Option<MockWorker>,
    authority: CredentialAuthority,
    credentials: Mutex<BTreeMap<String, Credential>>,
    _directory: TempDir,
    state: ProbeState,
    http: reqwest::Client,
    base: String,
    stop: Option<oneshot::Sender<()>>,
    cancel_mcp: Option<Box<dyn FnOnce() + Send>>,
    server: Option<JoinHandle<std::io::Result<()>>>,
}
impl Fixture {
    pub async fn start() -> Self {
        let directory =
            tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
        let catalog = DeviceCatalog::from_config(
            &Config::parse(include_str!("../../config/lab.example.yaml")).unwrap(),
        );
        let credential_authority = CredentialAuthority::new();
        let worker = MockWorker::start_authenticated(
            directory.path().join("probe.sqlite"),
            catalog,
            ManualClock::default(),
            vec![
                MockDevice::new(id("bench-uart-01"), "probe-uart".into(), vec![0, 255]),
                MockDevice::new(id("bench-probe-01"), "probe-debug".into(), vec![]),
                MockDevice::new(id("bench-usb-01"), "probe-usb".into(), vec![]),
            ],
            16,
            credential_authority.authenticator(),
        )
        .await
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let authority = listener.local_addr().unwrap().to_string();
        let mut credentials = BTreeMap::new();
        let clients = [
            ("alice", Role::Tester),
            ("bob", Role::Tester),
            ("observer", Role::Observer),
        ]
        .into_iter()
        .map(|(name, role)| {
            let credential = credential_authority.issue(id(name), role).unwrap();
            let client = worker.authenticated_client(credential.clone()).unwrap();
            credentials.insert(name.to_owned(), credential);
            (format!("probe-{name}"), client)
        })
        .collect();
        let state = ProbeState {
            clients: Arc::new(RwLock::new(clients)),
            dispatches: Arc::new(Mutex::new(BTreeMap::new())),
            sequence: Arc::new(AtomicU64::new(1)),
            suppress_next_response: Arc::new(AtomicBool::new(false)),
            pause_next_tool: Arc::new(Mutex::new(None)),
            authority: authority.clone(),
        };
        let (router, cancel_mcp) = router(state.clone());
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
        });
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        Self {
            worker: Some(worker),
            authority: credential_authority,
            credentials: Mutex::new(credentials),
            _directory: directory,
            state,
            http,
            base: format!("http://{authority}"),
            stop: Some(stop),
            cancel_mcp: Some(Box::new(cancel_mcp)),
            server: Some(server),
        }
    }
    // Synthetic fixture keys, not secrets or a provisioning API. Never print them.
    pub fn credential(&self, alias: &str) -> String {
        format!("probe-{alias}")
    }
    pub fn raw(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("{}{path}", self.base))
    }
    pub async fn http(&self, alias: &str, operation: &str, args: Value) -> Value {
        self.raw(Method::POST, &format!("/probe/{operation}"))
            .bearer_auth(self.credential(alias))
            .json(&args)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }
    pub async fn sdk(&self, alias: &str) -> SdkClient {
        let config = StreamableHttpClientTransportConfig::with_uri(format!("{}/mcp", self.base))
            .auth_header(self.credential(alias))
            .reinit_on_expired_session(false);
        assert!(!config.reinit_on_expired_session);
        let transport = StreamableHttpClientTransport::with_client(self.http.clone(), config);
        ClientConfig::default()
            .serve_with_lifecycle(
                transport,
                ClientLifecycleMode::Discover {
                    preferred_versions: vec![ProtocolVersion::V_2026_07_28],
                },
            )
            .await
            .unwrap()
    }
    pub fn set_identity(&self, alias: &str, principal: &str, role: Role) {
        let credential = self.authority.issue(id(principal), role).unwrap();
        let client = self
            .worker
            .as_ref()
            .unwrap()
            .authenticated_client(credential.clone())
            .unwrap();
        self.state
            .clients
            .write()
            .unwrap()
            .insert(self.credential(alias), client);
        let old = self
            .credentials
            .lock()
            .unwrap()
            .insert(alias.to_owned(), credential)
            .unwrap();
        self.authority.revoke(&old).unwrap();
    }
    pub fn set_role(&self, alias: &str, role: Role) {
        self.authority
            .change_role(&self.credentials.lock().unwrap()[alias], role)
            .unwrap();
    }
    pub fn revoke(&self, alias: &str) {
        // Keep the map's bound client cached to prove authority revocation wins.
        self.authority
            .revoke(&self.credentials.lock().unwrap()[alias])
            .unwrap();
    }
    pub fn dispatches(&self, operation: &str) -> u64 {
        *self
            .state
            .dispatches
            .lock()
            .unwrap()
            .get(operation)
            .unwrap_or(&0)
    }
    pub fn suppress_next_response(&self) {
        self.state
            .suppress_next_response
            .store(true, Ordering::SeqCst);
    }
    pub fn pause_next_tool(&self) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, observed) = oneshot::channel();
        let (resume, permit) = oneshot::channel();
        *self.state.pause_next_tool.lock().unwrap() = Some(DispatchPause {
            reached,
            resume: permit,
        });
        (observed, resume)
    }
    pub async fn seed_job(&self) -> Id {
        // Local setup only. No transport route exposes reads or worker control.
        let client = self.state.clients.read().unwrap()[&self.credential("bob")].clone();
        let context = || id("local-job-seed");
        let lease = client
            .acquire(
                context(),
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: TtlSeconds::default(),
                },
            )
            .await
            .unwrap();
        let read = client
            .read(
                context(),
                FixtureReadRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease.lease_id.clone(),
                    limit: ReadLimit::default(),
                },
            )
            .await
            .unwrap();
        client.release(context(), lease.lease_id).await.unwrap();
        read.job.id
    }
    pub async fn shutdown(mut self) {
        self.cancel_mcp.take().unwrap()();
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(Duration::from_secs(5), self.server.take().unwrap())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let report = self.worker.take().unwrap().shutdown().await.unwrap();
        // The only reads admitted are explicit local seed_job setup, never remote.
        assert!(report.read_attempts.values().all(|count| *count <= 1));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel_mcp.take() {
            cancel();
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

pub(super) async fn sdk_call(sdk: &SdkClient, operation: &str, args: Value) -> Value {
    let result = sdk
        .call_tool(
            CallToolRequestParams::new(operation.to_owned())
                .with_arguments(args.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let value = result.structured_content.unwrap();
    assert_eq!(result.is_error.unwrap_or(false), value["ok"] == false);
    value
}
pub(super) fn resource_value(resource: ReadResourceResult) -> Value {
    match &resource.contents[0] {
        ResourceContents::TextResourceContents { text, .. } => serde_json::from_str(text).unwrap(),
        _ => panic!("expected text fixture resource"),
    }
}
