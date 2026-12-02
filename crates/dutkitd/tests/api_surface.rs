//! Network tests mount the actual product router. Only credential injection is
//! synthetic; no alternate routes, operation service or session implementation.
use axum::{
    extract::Request,
    middleware::{self, Next},
};
use dutkit_core::{clock::MonotonicClock, config::Config, policy::Role, resources::DeviceCatalog};
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, ReadLimit, TtlSeconds};
use dutkitd::{
    api::{self, Application, RequestAccess, router},
    auth::{Credential, CredentialAuthority},
    worker::{AuthenticatedClient, FixtureReadRequest, MockDevice, MockWorker},
};
use reqwest::{Method, RequestBuilder};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{
        CallToolRequestParams, ClientConfig, ProtocolVersion, ReadResourceRequestParams,
        ResourceContents,
    },
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}
type Sdk = RunningService<RoleClient, ClientConfig>;
struct Fixture {
    worker: MockWorker,
    _directory: tempfile::TempDir,
    authority: CredentialAuthority,
    credentials: HashMap<String, Credential>,
    clients: HashMap<String, AuthenticatedClient>,
    http: reqwest::Client,
    base: String,
    stop: Box<dyn FnOnce() + Send>,
    server: tokio::task::JoinHandle<()>,
}
impl Fixture {
    async fn start() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let authority = CredentialAuthority::new();
        let clock = MonotonicClock::default();
        let worker = MockWorker::start_authenticated(
            directory.path().join("db"),
            DeviceCatalog::from_config(
                &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
            ),
            clock.clone(),
            vec![
                MockDevice::new(id("bench-uart-01"), "private-identity".into(), vec![1, 2]),
                MockDevice::new(id("bench-probe-01"), "private-probe".into(), vec![]),
            ],
            64,
            authority.authenticator(),
        )
        .await
        .unwrap();
        let mut credentials = HashMap::new();
        let mut clients = HashMap::new();
        let mut access_map = HashMap::new();
        for (alias, principal, role) in [
            ("alice", "alice", Role::Tester),
            ("bob", "bob", Role::Tester),
            ("observer", "observer", Role::Observer),
            ("alice-limited", "alice", Role::Observer),
        ] {
            let credential = authority.issue(id(principal), role).unwrap();
            let client = worker.authenticated_client(credential.clone()).unwrap();
            credentials.insert(alias.to_owned(), credential);
            clients.insert(alias.to_owned(), client.clone());
            access_map.insert(format!("Bearer synthetic-{alias}"), (client, id(principal)));
        }
        let access_map = Arc::new(access_map);
        let sequence = Arc::new(AtomicU64::new(1));
        let (app, stop) = router(Application::new(clock));
        let app = app.layer(middleware::from_fn(
            move |mut request: Request, next: Next| {
                let access_map = access_map.clone();
                let sequence = sequence.clone();
                async move {
                    if let Some((client, principal)) = request
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| access_map.get(v))
                    {
                        let access = RequestAccess {
                            client: client.clone(),
                            principal_id: principal.clone(),
                            request_id: id(&format!(
                                "req-{}",
                                sequence.fetch_add(1, Ordering::Relaxed)
                            )),
                        };
                        request.extensions_mut().insert(access);
                    }
                    next.run(request).await
                }
            },
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let http = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap();
        Self {
            worker,
            _directory: directory,
            authority,
            credentials,
            clients,
            http,
            base,
            stop: Box::new(stop),
            server,
        }
    }
    fn request(&self, alias: &str, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(format!("synthetic-{alias}"))
    }
    fn mcp(&self, alias: &str, session: Option<&str>, method: Method) -> RequestBuilder {
        let request = self
            .request(alias, method, "/mcp")
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2025-03-26");
        if let Some(session) = session {
            request.header("mcp-session-id", session)
        } else {
            request
        }
    }
    async fn sdk(&self, alias: &str, legacy: bool) -> Sdk {
        let config = StreamableHttpClientTransportConfig::with_uri(format!("{}/mcp", self.base))
            .auth_header(format!("synthetic-{alias}"))
            .reinit_on_expired_session(false);
        let transport = StreamableHttpClientTransport::with_client(self.http.clone(), config);
        let lifecycle = if legacy {
            ClientLifecycleMode::Initialize
        } else {
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            }
        };
        ClientConfig::default()
            .serve_with_lifecycle(transport, lifecycle)
            .await
            .unwrap()
    }
    async fn initialize(&self, alias: &str) -> String {
        let response = self.mcp(alias,None,Method::POST).json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"dutkit-network-test","version":"1"}}})).send().await.unwrap();
        assert_eq!(response.status(), 200);
        let session = response
            .headers()
            .get("mcp-session-id")
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let _ = response.text().await.unwrap();
        assert_eq!(
            self.mcp(alias, Some(&session), Method::POST)
                .json(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .send()
                .await
                .unwrap()
                .status(),
            202
        );
        session
    }
    async fn seed_job(&self) -> Id {
        let client = &self.clients["bob"];
        let lease = client
            .acquire(
                id("seed"),
                AcquireRequest {
                    device_id: id("bench-uart-01"),
                    ttl_seconds: TtlSeconds::default(),
                },
            )
            .await
            .unwrap();
        let read = client
            .read(
                id("seed"),
                FixtureReadRequest {
                    device_id: id("bench-uart-01"),
                    lease_id: lease.lease_id.clone(),
                    limit: ReadLimit::default(),
                },
            )
            .await
            .unwrap();
        client.release(id("seed"), lease.lease_id).await.unwrap();
        read.job.id
    }
    async fn shutdown(self) {
        (self.stop)();
        self.server.abort();
        assert!(
            self.worker
                .shutdown()
                .await
                .unwrap()
                .read_attempts
                .values()
                .all(|n| *n <= 1)
        );
    }
}
async fn call(sdk: &Sdk, name: &str, arguments: Value) -> Value {
    let result = sdk
        .call_tool(
            CallToolRequestParams::new(name.to_owned())
                .with_arguments(arguments.as_object().unwrap().clone()),
        )
        .await
        .unwrap();
    let value = result.structured_content.unwrap();
    assert_eq!(result.is_error.unwrap_or(false), value["ok"] == false);
    value
}

#[tokio::test]
async fn product_http_is_strict_and_authorized_and_projects_actual_deadlines() {
    let f = Fixture::start().await;
    for path in ["/api/v1/health", "/api/v1/openapi.json", "/mcp"] {
        let response = f
            .http
            .get(format!("{}{path}", f.base))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "UNAUTHORIZED"
        );
    }
    for path in [
        "/api/v1/devices?owner=alice",
        "/api/v1/devices?kind=wrong",
        "/api/v1/devices?limit=0",
        "/api/v1/devices?kind=uart&kind=usb",
        "/api/v1/health?unused=1",
        "/api/v1/devices/not%2Fa%2Fpath",
    ] {
        let response = f.request("alice", Method::GET, path).send().await.unwrap();
        assert_eq!(response.status(), 400, "{path}");
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "INVALID_ARGUMENT"
        );
    }
    for args in [
        json!({"device_id":"bench-uart-01","owner":"bob"}),
        json!({"device_id":"bench-uart-01","ttl_seconds":0}),
        json!({"device_id":"bench-uart-01","ttl_seconds":601}),
        json!({"device_id":"bench-uart-01","ttl_seconds":15.5}),
    ] {
        let response = f
            .request("alice", Method::POST, "/api/v1/leases")
            .json(&args)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 400);
    }
    let too_large = f
        .request("alice", Method::POST, "/api/v1/leases")
        .header("content-type", "application/json")
        .body(vec![b' '; 65_537])
        .send()
        .await
        .unwrap();
    assert_eq!(too_large.status(), 413);
    assert_eq!(
        too_large.json::<Value>().await.unwrap()["error"]["code"],
        "INVALID_ARGUMENT"
    );
    let lease: Value = f
        .request("alice", Method::POST, "/api/v1/leases")
        .json(&json!({"device_id":"bench-uart-01"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lease["ok"], true);
    assert!(lease["data"]["expires_in_ms"].as_u64().unwrap() <= 60_000);
    assert!(lease["data"]["expires_in_ms"].as_u64().unwrap() > 59_000);
    let lease_id = lease["data"]["lease_id"].as_str().unwrap();
    assert_eq!(lease["data"]["group_id"], "bench-board-01");
    let members = lease["data"]["members"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    assert!(members.contains(&json!("bench-uart-01")));
    assert!(members.contains(&json!("bench-probe-01")));
    let renew: Value = f
        .request(
            "alice",
            Method::POST,
            &format!("/api/v1/leases/{lease_id}/renew"),
        )
        .json(&json!({"ttl_seconds":15}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(renew["ok"], true);
    assert_eq!(renew["data"]["group_id"], lease["data"]["group_id"]);
    assert_eq!(renew["data"]["members"], lease["data"]["members"]);
    assert!(renew["data"]["expires_in_ms"].as_u64().unwrap() <= 15_000);
    assert_eq!(
        f.request("bob", Method::DELETE, &format!("/api/v1/leases/{lease_id}"))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for _ in 0..2 {
        assert_eq!(
            f.request(
                "alice",
                Method::DELETE,
                &format!("/api/v1/leases/{lease_id}")
            )
            .send()
            .await
            .unwrap()
            .status(),
            200
        );
    }
    let devices: Value = f
        .request("alice", Method::GET, "/api/v1/devices")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let text = devices.to_string();
    assert!(!text.contains("private-identity"));
    assert!(!text.contains("/dev/"));
    assert!(!text.contains("group_id"));
    f.shutdown().await;
}

async fn cross_transport_conflict(legacy: bool) {
    let f = Fixture::start().await;
    let sdk = f.sdk("bob", legacy).await;
    let tools = sdk.list_all_tools().await.unwrap();
    assert_eq!(tools.len(), 11);
    assert!(tools.iter().any(|tool| tool.name == "debug_status"));
    assert!(tools.iter().any(|tool| tool.name == "uart_read_logs"));
    assert!(tools.iter().any(|tool| tool.name == "uart_test_exchange"));
    let http = async {
        f.request("alice", Method::POST, "/api/v1/leases")
            .json(&json!({"device_id":"bench-uart-01"}))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let mcp = call(&sdk, "lab_acquire", json!({"device_id":"bench-probe-01"}));
    let (a, b) = tokio::join!(http, mcp);
    assert_eq!([&a, &b].iter().filter(|v| v["ok"] == true).count(), 1);
    assert_eq!(
        [&a, &b]
            .iter()
            .filter(|v| v["error"]["code"] == "BUSY")
            .count(),
        1
    );
    assert_eq!(
        call(&sdk, "lab_health", json!({})).await["data"]["backend"],
        "mock"
    );
    assert_eq!(
        call(
            &sdk,
            "lab_acquire",
            json!({"device_id":"bench-uart-01","owner":"alice"})
        )
        .await["error"]["code"],
        "INVALID_ARGUMENT"
    );
    let resources = sdk.list_all_resources().await.unwrap();
    assert_eq!(resources.len(), 2);
    sdk.cancel().await.unwrap();
    f.shutdown().await;
}
#[tokio::test]
async fn real_sdk_discover_and_http_share_group_lock() {
    cross_transport_conflict(false).await;
}
#[tokio::test]
async fn real_sdk_legacy_initialize_and_http_share_group_lock() {
    cross_transport_conflict(true).await;
}

#[tokio::test]
async fn legacy_session_isolation_covers_post_sse_delete_and_current_roles() {
    let f = Fixture::start().await;
    let session = f.initialize("alice").await;
    for foreign in [session.as_str(), "unknown-session"] {
        for method in [Method::GET, Method::DELETE, Method::POST] {
            let mut request = f.mcp("bob", Some(foreign), method.clone());
            if method == Method::POST {
                request = request
                    .json(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}));
            }
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), 404, "{method}");
            assert_eq!(
                response.json::<Value>().await.unwrap()["error"]["code"],
                "NOT_FOUND"
            );
        }
    }
    let list = f
        .mcp("alice", Some(&session), Method::POST)
        .json(&json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(list.status(), 200);
    assert!(list.text().await.unwrap().contains("lab_health"));
    // Same principal, DIFFERENT credential/role: Parts must come from this
    // request, not the initialize client's credential captured in the session.
    let response = f.mcp("alice-limited",Some(&session),Method::POST).json(&json!({"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"lab_acquire","arguments":{"device_id":"bench-uart-01"}}})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.text().await.unwrap().contains("FORBIDDEN"));
    f.authority
        .change_role(&f.credentials["alice"], Role::Observer)
        .unwrap();
    let response = f.mcp("alice",Some(&session),Method::POST).json(&json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"lab_acquire","arguments":{"device_id":"bench-uart-01"}}})).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let text = response.text().await.unwrap();
    assert!(text.contains("FORBIDDEN"));
    f.authority.revoke(&f.credentials["alice"]).unwrap();
    for method in [Method::GET, Method::DELETE, Method::POST] {
        let response = f.mcp("alice", Some(&session), method).send().await.unwrap();
        assert_eq!(response.status(), 401);
    }
    assert_eq!(
        f.request("alice", Method::GET, "/api/v1/openapi.json")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let response = f
        .mcp("alice-limited", Some(&session), Method::POST)
        .json(&json!({"jsonrpc":"2.0","id":9,"method":"tools/list","params":{}}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(response.text().await.unwrap().contains("lab_health"));
    f.shutdown().await;
}

#[tokio::test]
async fn legacy_sessions_are_bounded_and_owner_delete_reclaims_capacity() {
    let f = Fixture::start().await;
    let mut sessions = Vec::new();
    for _ in 0..api::MAX_SESSIONS {
        sessions.push(f.initialize("alice").await);
    }
    let response = f.mcp("alice",None,Method::POST).json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"capacity-test","version":"1"}}})).send().await.unwrap();
    assert_eq!(response.status(), 429);
    assert_eq!(
        response.json::<Value>().await.unwrap()["error"]["code"],
        "RATE_LIMITED"
    );
    assert_eq!(
        f.mcp("alice", Some(&sessions[0]), Method::DELETE)
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    let _ = f.initialize("alice").await;
    f.shutdown().await;
}

#[tokio::test]
async fn owned_job_acl_and_safe_resources_use_the_same_operation_service() {
    let f = Fixture::start().await;
    let job = f.seed_job().await;
    assert_eq!(
        f.request(
            "alice",
            Method::GET,
            &format!("/api/v1/jobs/{}", job.as_str())
        )
        .send()
        .await
        .unwrap()
        .status(),
        403
    );
    let response: Value = f
        .request(
            "bob",
            Method::GET,
            &format!("/api/v1/jobs/{}", job.as_str()),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["data"]["owner"], "bob");
    assert_eq!(response["data"]["state"], "succeeded");
    let sdk = f.sdk("alice", true).await;
    let resource = sdk
        .read_resource(ReadResourceRequestParams::new(format!(
            "lab://jobs/{}",
            job.as_str()
        )))
        .await
        .unwrap();
    let ResourceContents::TextResourceContents { text, .. } = &resource.contents[0] else {
        panic!("expected text")
    };
    let value: Value = serde_json::from_str(text).unwrap();
    assert_eq!(value["error"]["code"], "FORBIDDEN");
    let response = f
        .request(
            "alice",
            Method::POST,
            &format!("/api/v1/jobs/{}/cancel", job.as_str()),
        )
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
    sdk.cancel().await.unwrap();
    f.shutdown().await;
}

#[tokio::test]
async fn openapi_describes_exact_routes_strict_schemas_auth_and_error_mapping() {
    let f = Fixture::start().await;
    let doc: Value = f
        .request("observer", Method::GET, "/api/v1/openapi.json")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(
        doc["components"]["securitySchemes"]["bearerAuth"]["scheme"],
        "bearer"
    );
    assert_eq!(doc["paths"].as_object().unwrap().len(), 12);
    assert_eq!(
        doc["paths"]["/api/v1/devices/{id}/debug-status"]["get"]["operationId"],
        "debug_status"
    );
    assert_eq!(
        doc["paths"]["/api/v1/devices/{id}/logs"]["get"]["operationId"],
        "uart_read_logs"
    );
    let acquire = &doc["paths"]["/api/v1/leases"]["post"];
    assert_eq!(
        acquire["requestBody"]["content"]["application/json"]["schema"]["additionalProperties"],
        false
    );
    assert!(acquire["responses"].get("409").is_some());
    assert!(acquire["responses"].get("413").is_some());
    assert_eq!(
        f.request("observer", Method::POST, "/api/v1/leases")
            .json(&json!({"device_id":"bench-uart-01"}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        f.request("observer", Method::GET, "/api/v1/devices/unknown")
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    assert_eq!(
        f.request("observer", Method::POST, "/api/v1/health")
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    for path in [
        "/api/v1/operator/force-unlock",
        "/api/v1/devices/bench-uart-01/uart/logs",
        "/api/v1/devices/bench-probe-01/debug/status",
    ] {
        assert_eq!(
            f.request("alice", Method::GET, path)
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    f.shutdown().await;
}

#[test]
fn canonical_domain_errors_have_stable_http_status_and_safe_envelopes() {
    for (code, status) in [
        (ErrorCode::Unauthorized, 401),
        (ErrorCode::Forbidden, 403),
        (ErrorCode::NotFound, 404),
        (ErrorCode::Busy, 409),
        (ErrorCode::LeaseExpired, 409),
        (ErrorCode::DeviceOffline, 503),
        (ErrorCode::IdentityChanged, 409),
        (ErrorCode::Timeout, 504),
        (ErrorCode::RateLimited, 429),
        (ErrorCode::ApprovalRequired, 403),
        (ErrorCode::InvalidArgument, 400),
        (ErrorCode::OutcomeUnknown, 503),
    ] {
        assert_eq!(api::http_status(code).as_u16(), status);
        let value = serde_json::to_value(dutkit_protocol::ApiResponse::<()>::failure(
            id("request"),
            code,
        ))
        .unwrap();
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"]["retryable"], false);
        assert_eq!(value["error"]["message"], code.to_string());
        assert!(value.get("data").is_none());
    }
}
