#![cfg(target_os = "linux")]
use dutkit_protocol::Id;
use dutkitd::{
    auth_file::{BearerRole, CredentialFile},
    server::GatewayServer,
    startup::StartupPaths,
};
use reqwest::{Client, StatusCode};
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
            config: dir.path().join("lab.yaml"),
            runtime_dir: dir.path().join("runtime"),
            credentials: dir.path().join("credentials.json"),
            fixtures: dir.path().join("fixtures.json"),
        };
        fs::create_dir(&paths.runtime_dir).unwrap();
        fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
        write(
            &paths.config,
            include_bytes!("../../../config/lab.example.yaml"),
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
    async fn shutdown(&mut self) {
        self.stop.take().unwrap().send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), self.task.take().unwrap())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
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
