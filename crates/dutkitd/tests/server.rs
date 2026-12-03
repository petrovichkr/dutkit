#![cfg(target_os = "linux")]
use dutkit_protocol::Id;
use dutkitd::{
    auth_file::{BearerRole, CredentialFile},
    server::GatewayServer,
    startup::StartupPaths,
};
use reqwest::{Client, StatusCode};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use tokio::sync::oneshot;

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}
fn write(path: &std::path::Path, value: &[u8]) {
    fs::write(path, value).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
struct Fixture {
    _dir: tempfile::TempDir,
    paths: StartupPaths,
    store: CredentialFile,
    alice: String,
    bob: String,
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
        write(
            &paths.config,
            include_bytes!("../../../config/lab.example.toml"),
        );
        write(
            &paths.fixtures,
            &serde_json::to_vec(&json!({"schema_version":1,"devices":[
                {"device_id":"bench-uart-01","identity":"mock-uart","bytes":[]},
                {"device_id":"bench-probe-01","identity":"mock-probe","bytes":[]},
                {"device_id":"bench-usb-01","identity":"mock-usb","bytes":[]}
            ]}))
            .unwrap(),
        );
        let mut store = CredentialFile::default();
        let alice = store
            .issue(id("alice-key"), id("alice"), BearerRole::Tester)
            .unwrap()
            .expose_secret()
            .to_owned();
        let bob = store
            .issue(id("bob-key"), id("bob"), BearerRole::Tester)
            .unwrap()
            .expose_secret()
            .to_owned();
        write(&paths.credentials, &store.to_json().unwrap());
        Self {
            _dir: dir,
            paths,
            store,
            alice,
            bob,
        }
    }
    fn persist(&self) {
        write(&self.paths.credentials, &self.store.to_json().unwrap());
    }
}
struct Running {
    base: String,
    stop: Option<oneshot::Sender<()>>,
    task: Option<
        tokio::task::JoinHandle<
            Result<dutkitd::worker::WorkerReport, dutkitd::server::ServerError>,
        >,
    >,
}
impl Running {
    async fn start(fixture: &Fixture) -> Self {
        let server = GatewayServer::bind(&fixture.paths, Some(0), vec![])
            .await
            .unwrap();
        let base = format!("http://{}", server.address().unwrap());
        let (stop, wait) = oneshot::channel();
        let task = tokio::spawn(server.run(async {
            let _ = wait.await;
        }));
        Self {
            base,
            stop: Some(stop),
            task: Some(task),
        }
    }
    async fn shutdown(&mut self) -> dutkitd::worker::WorkerReport {
        self.stop.take().unwrap().send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.task.take().unwrap())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}
fn client() -> Client {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

fn configure_stands(paths: &StartupPaths) {
    let config = fs::read_to_string(&paths.config)
        .unwrap()
        .replace("schema_version = 1", "schema_version = 2")
        .replace(
            "permissions = [\"read_logs\", \"approved_test_exchange\"]",
            "permissions = [\"read_logs\", \"approved_test_exchange\", \"uart_stream\"]",
        )
        .replace(
            "physical_resource_group = \"bench-board-01\"\nprofile",
            "physical_resource_group = \"bench-probe-01\"\nprofile",
        );
    write(
        &paths.config,
        format!(
            "{config}\n\
             [[stands]]\n\
             id = \"main\"\n\
             physical_resource_groups = [\"bench-board-01\", \"bench-probe-01\"]\n\
             uart_stream_principals = [\"alice\"]\n\
             [[stands]]\n\
             id = \"other\"\n\
             physical_resource_groups = [\"bench-usb-01\"]\n"
        )
        .as_bytes(),
    );
    let mut fixtures: Value = serde_json::from_slice(&fs::read(&paths.fixtures).unwrap()).unwrap();
    fixtures["devices"][0]["test_profiles"] = json!(["mock-loopback-v1"]);
    write(&paths.fixtures, &serde_json::to_vec(&fixtures).unwrap());
}

#[tokio::test]
async fn stand_gateway_shares_atomic_leases_and_current_authority_across_http_and_mcp() {
    let mut fixture = Fixture::new();
    configure_stands(&fixture.paths);
    let mut running = Running::start(&fixture).await;
    let http = client();
    let api = format!("{}/api/v1", running.base);
    let mcp = ClientConfig::default()
        .serve(StreamableHttpClientTransport::with_client(
            http.clone(),
            StreamableHttpClientTransportConfig::with_uri(format!("{}/mcp", running.base))
                .auth_header(fixture.bob.clone()),
        ))
        .await
        .unwrap();
    let tools = mcp.list_all_tools().await.unwrap();
    assert!(tools.iter().any(|tool| tool.name == "lab_stand_lease_get"));
    let doc: Value = http
        .get(format!("{api}/openapi.json"))
        .bearer_auth(&fixture.alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        doc["paths"]["/api/v1/stand-leases/{id}"]["delete"]["operationId"],
        "lab_stand_release"
    );

    let list = |token: &str| http.get(format!("{api}/stands")).bearer_auth(token);
    let alice_catalog: Value = list(&fixture.alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_catalog = mcp
        .call_tool(CallToolRequestParams::new("lab_list_stands"))
        .await
        .unwrap()
        .structured_content
        .unwrap();
    assert_eq!(alice_catalog["data"][0]["stand_id"], "main");
    assert_eq!(alice_catalog["data"][0]["state"], "available");
    assert!(
        alice_catalog["data"][0]["interfaces"][1]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("uart_stream"))
    );
    assert!(!bob_catalog.to_string().contains("uart_stream"));
    for private in ["principal", "group_id", "mock-uart", "alice", "/dev/"] {
        assert!(!alice_catalog.to_string().contains(private));
    }

    let acquire = |token: &str, body: Value| {
        http.post(format!("{api}/stand-leases"))
            .bearer_auth(token)
            .json(&body)
    };
    assert_eq!(
        acquire(&fixture.alice, json!({"stand_id":"main","owner":"bob"}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let (a, b) = tokio::join!(
        acquire(&fixture.alice, json!({"stand_id":"main"})).send(),
        mcp.call_tool(
            CallToolRequestParams::new("lab_stand_acquire").with_arguments(
                json!({"stand_id":"main","ttl_seconds":15})
                    .as_object()
                    .unwrap()
                    .clone(),
            )
        )
    );
    let a: Value = a.unwrap().json().await.unwrap();
    let b = b.unwrap().structured_content.unwrap();
    let (grant, winner, loser) = if a["ok"] == true {
        assert_eq!(b["error"]["code"], "BUSY");
        (&a["data"], &fixture.alice, &fixture.bob)
    } else {
        assert_eq!(a["error"]["code"], "BUSY");
        assert_eq!(b["ok"], true);
        (&b["data"], &fixture.bob, &fixture.alice)
    };
    assert_eq!(grant["interfaces"].as_array().unwrap().len(), 2);
    assert_eq!(grant["state"], "active");
    assert!((1..=60_000).contains(&grant["expires_in_ms"].as_u64().unwrap()));
    let lease = grant["lease_id"].as_str().unwrap();
    let lease_url = format!("{api}/stand-leases/{lease}");
    let current_url = format!("{api}/stands/main/lease");
    assert_eq!(
        http.get(&lease_url)
            .bearer_auth(loser)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let absent: Value = http
        .get(&current_url)
        .bearer_auth(loser)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(absent["data"], json!({"lease":null}));
    let busy: Value = list(loser).send().await.unwrap().json().await.unwrap();
    assert_eq!(busy["data"][0]["state"], "busy");
    assert!(!busy.to_string().contains(lease));
    let independent: Value = acquire(loser, json!({"stand_id":"other"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(independent["ok"], true);
    for (token, invalid_lease) in [
        (loser, lease),
        (loser, independent["data"]["lease_id"].as_str().unwrap()),
    ] {
        assert!(
            !http
                .get(format!(
                    "{api}/devices/bench-uart-01/logs?lease_id={invalid_lease}"
                ))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        assert!(
            !http
                .post(format!("{api}/uart/test-exchange"))
                .bearer_auth(token)
                .json(&json!({
                    "device_id":"bench-uart-01",
                    "lease_id":invalid_lease,
                    "test_profile_id":"mock-loopback-v1",
                    "idempotency_key":"stand-isolation"
                }))
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
    }
    let legacy = http
        .post(format!("{api}/leases"))
        .bearer_auth(loser)
        .json(&json!({"device_id":"bench-probe-01"}))
        .send()
        .await
        .unwrap();
    assert_eq!(legacy.status(), StatusCode::BAD_REQUEST);
    let legacy: Value = legacy.json().await.unwrap();
    assert_eq!(legacy["error"]["code"], "INVALID_ARGUMENT");

    let renewed: Value = http
        .post(format!("{lease_url}/renew"))
        .bearer_auth(winner)
        .json(&json!({"ttl_seconds":600}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(renewed["data"]["interfaces"], grant["interfaces"]);
    assert!(renewed["data"]["expires_in_ms"].as_u64().unwrap() > 60_000);
    for credential in &mut fixture.store.credentials {
        credential.role = BearerRole::Observer;
    }
    fixture.persist();
    assert_eq!(
        http.post(format!("{lease_url}/renew"))
            .bearer_auth(winner)
            .json(&json!({"ttl_seconds":15}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let current: Value = http
        .get(&current_url)
        .bearer_auth(winner)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(current["data"]["lease"]["lease_id"], lease);
    assert!(!current.to_string().contains("uart_stream"));
    assert!(!current.to_string().contains("approved_test_exchange"));
    assert!(!current.to_string().contains("read_logs"));
    for _ in 0..2 {
        let released: Value = http
            .delete(&lease_url)
            .bearer_auth(winner)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(released["data"]["state"], "released");
        assert_eq!(released["data"]["expires_in_ms"], 0);
    }
    mcp.cancel().await.unwrap();
    let report = running.shutdown().await;
    assert!(report.read_attempts.values().all(|count| *count == 0));
    assert!(report.exchange_attempts.values().all(|count| *count == 0));
}

#[tokio::test]
async fn stand_startup_leaves_a_v1_runtime_database_unchanged() {
    let fixture = Fixture::new();
    let mut running = Running::start(&fixture).await;
    running.shutdown().await;
    let path = fixture.paths.runtime_dir.join("runtime.sqlite");
    let before = fs::read(&path).unwrap();
    configure_stands(&fixture.paths);
    assert!(
        GatewayServer::bind(&fixture.paths, Some(0), vec![])
            .await
            .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), before);
}

#[tokio::test]
async fn actual_gateway_reloads_credentials_and_blocks_old_roles_and_tokens() {
    let mut fixture = Fixture::new();
    let mut running = Running::start(&fixture).await;
    let http = client();
    let health = format!("{}/api/v1/health", running.base);
    assert_eq!(
        http.get(&health).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let result: Value = http
        .get(&health)
        .bearer_auth(&fixture.alice)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["data"]["backend"], "mock");
    let acquire = format!("{}/api/v1/leases", running.base);
    let response: Value = http
        .post(&acquire)
        .bearer_auth(&fixture.alice)
        .json(&json!({"device_id":"bench-uart-01"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(response["ok"], true);
    let lease = response["data"]["lease_id"].as_str().unwrap();
    let busy: Value = http
        .post(&acquire)
        .bearer_auth(&fixture.bob)
        .json(&json!({"device_id":"bench-probe-01"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(busy["error"]["code"], "BUSY");
    fixture.store.credentials[0].role = BearerRole::Observer;
    fixture.persist();
    let denied: Value = http
        .post(&acquire)
        .bearer_auth(&fixture.alice)
        .json(&json!({"device_id":"bench-usb-01"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(denied["error"]["code"], "FORBIDDEN");
    assert_eq!(
        http.delete(format!("{}/api/v1/leases/{lease}", running.base))
            .bearer_auth(&fixture.alice)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    fixture.store.revoke(&id("alice-key")).unwrap();
    fixture.persist();
    assert_eq!(
        http.get(&health)
            .bearer_auth(&fixture.alice)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    write(&fixture.paths.credentials, b"invalid secret fixture");
    assert_eq!(
        http.get(&health)
            .bearer_auth(&fixture.bob)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    fixture.persist();
    assert_eq!(
        http.get(&health)
            .bearer_auth(&fixture.bob)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    running.shutdown().await;
}

#[tokio::test]
async fn actual_gateway_headers_unknown_inputs_and_all_mcp_methods_fail_closed() {
    let fixture = Fixture::new();
    let mut running = Running::start(&fixture).await;
    let http = client();
    for method in [
        reqwest::Method::GET,
        reqwest::Method::POST,
        reqwest::Method::DELETE,
        reqwest::Method::OPTIONS,
    ] {
        assert_eq!(
            http.request(method, format!("{}/mcp", running.base))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    for header in [
        ("Host", "attacker.example:8765"),
        ("Origin", "http://attacker.example"),
    ] {
        let response = http
            .get(format!("{}/api/v1/health", running.base))
            .bearer_auth(&fixture.alice)
            .header(header.0, header.1)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = response.text().await.unwrap();
        assert!(!body.contains(&fixture.alice));
        assert!(!body.contains("/tmp/"));
    }
    let result: Value = http
        .post(format!("{}/api/v1/leases", running.base))
        .bearer_auth(&fixture.alice)
        .json(&json!({"device_id":"bench-uart-01", "owner":"bob"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(result["error"]["code"], "INVALID_ARGUMENT");
    running.shutdown().await;
}

#[tokio::test]
async fn actual_gateway_concurrent_acquire_uses_core_busy_not_reload_contention() {
    let fixture = Fixture::new();
    let mut running = Running::start(&fixture).await;
    let http = client();
    let a = http
        .post(format!("{}/api/v1/leases", running.base))
        .bearer_auth(&fixture.alice)
        .json(&json!({"device_id":"bench-uart-01"}));
    let b = http
        .post(format!("{}/api/v1/leases", running.base))
        .bearer_auth(&fixture.bob)
        .json(&json!({"device_id":"bench-probe-01"}));
    let (a, b) = tokio::join!(a.send(), b.send());
    let a: Value = a.unwrap().json().await.unwrap();
    let b: Value = b.unwrap().json().await.unwrap();
    assert_eq!(
        usize::from(a["ok"] == true) + usize::from(b["ok"] == true),
        1
    );
    assert!(a["error"]["code"] == "BUSY" || b["error"]["code"] == "BUSY");
    running.shutdown().await;
}
