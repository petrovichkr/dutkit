//! Disposable product mock gateway only. Never probes OpenOCD or physical devices.
#![cfg(target_os = "linux")]
use dutkit_protocol::Id;
use dutkitd::{
    auth_file::{BearerRole, CredentialFile},
    server::GatewayServer,
    startup::{PreparedGateway, StartupError, StartupPaths},
};
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

fn private(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn paths(root: &Path, service: Value, kind: &str) -> (StartupPaths, String, std::path::PathBuf) {
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let paths = StartupPaths {
        config: root.join("lab.toml"),
        credentials: root.join("credentials.json"),
        fixtures: root.join("fixtures.json"),
        runtime_dir: root.join("runtime"),
    };
    fs::create_dir(&paths.runtime_dir).unwrap();
    fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
    private(
        &paths.config,
        include_bytes!("../../../config/lab.example.toml"),
    );
    private(&paths.fixtures, &serde_json::to_vec(&json!({"schema_version":1,"devices":[{"device_id":kind,"identity":"private-probe-serial","bytes":[],"debug_service":service}]})).unwrap());
    let mut credentials = CredentialFile::default();
    let token = credentials
        .issue(
            Id::try_from("observer-key".to_owned()).unwrap(),
            Id::try_from("observer".to_owned()).unwrap(),
            BearerRole::Observer,
        )
        .unwrap()
        .expose_secret()
        .to_owned();
    private(&paths.credentials, &credentials.to_json().unwrap());
    let token_file = root.join("observer.token");
    private(&token_file, token.as_bytes());
    (paths, token, token_file)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_http_and_official_sdk_share_safe_observer_projection() {
    for service in [
        Value::Null,
        json!({"running":false}),
        json!({"running":true}),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (paths, token, token_file) = paths(directory.path(), service.clone(), "bench-probe-01");
        let server = GatewayServer::bind(&paths, Some(0), vec![]).await.unwrap();
        let base = format!("http://{}", server.address().unwrap());
        let (stop, wait) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(server.run(async {
            let _ = wait.await;
        }));
        let http = reqwest::Client::builder()
            .no_proxy()
            .retry(reqwest::retry::never())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap();
        let transport = StreamableHttpClientTransport::with_client(
            http.clone(),
            StreamableHttpClientTransportConfig::with_uri(format!("{base}/mcp"))
                .auth_header(token.clone())
                .reinit_on_expired_session(false),
        );
        let sdk = ClientConfig::default().serve(transport).await.unwrap();
        let result = sdk
            .call_tool(
                CallToolRequestParams::new("debug_status").with_arguments(
                    json!({"device_id":"bench-probe-01"})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
            )
            .await
            .unwrap();
        let mcp = result.structured_content.unwrap();
        assert_eq!(mcp["ok"], true);
        let expected = if service.is_null() {
            "not_configured"
        } else if service["running"] == true {
            "running"
        } else {
            "stopped"
        };
        assert_eq!(
            mcp["data"],
            json!({"device_id":"bench-probe-01","probe_availability":"ready","service_state":expected,"backend":"mock"})
        );
        let url = format!("{base}/api/v1/devices/bench-probe-01/debug-status");
        let direct = http
            .get(&url)
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(direct["data"], mcp["data"]);
        let cli_base = base.clone();
        let output = tokio::task::spawn_blocking(move || {
            Command::new(env!("CARGO_BIN_EXE_dutkit"))
                .env_remove("DUTKIT_TOKEN_FILE")
                .args(["--endpoint", &cli_base, "--output", "json", "--token-file"])
                .arg(token_file)
                .args(["debug", "status", "bench-probe-01"])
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
        assert!(output.stderr.is_empty());
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["data"],
            mcp["data"]
        );
        assert_eq!(http.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(
            http.get(&url)
                .bearer_auth(&token)
                .header("host", "evil.example")
                .send()
                .await
                .unwrap()
                .status(),
            403
        );
        for field in [
            "owner", "role", "host", "port", "command", "running", "lease_id",
        ] {
            assert_eq!(
                http.get(format!("{url}?{field}=forbidden"))
                    .bearer_auth(&token)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                400
            );
            let mut args = json!({"device_id":"bench-probe-01"});
            args[field] = json!("forbidden");
            let result = sdk
                .call_tool(
                    CallToolRequestParams::new("debug_status")
                        .with_arguments(args.as_object().unwrap().clone()),
                )
                .await
                .unwrap()
                .structured_content
                .unwrap();
            assert_eq!(result["error"]["code"], "INVALID_ARGUMENT");
        }
        for (device, status, code) in [
            ("bench-uart-01", 403, "FORBIDDEN"),
            ("missing", 404, "NOT_FOUND"),
        ] {
            let response = http
                .get(format!("{base}/api/v1/devices/{device}/debug-status"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), status);
            assert_eq!(
                response.json::<Value>().await.unwrap()["error"]["code"],
                code
            );
        }
        let inventory = http
            .get(format!("{base}/api/v1/devices/bench-probe-01"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(inventory["data"]["leased"], false);
        assert_eq!(inventory["data"]["executing"], false);
        assert!(!mcp.to_string().contains("private-probe-serial"));
        sdk.cancel().await.unwrap();
        stop.send(()).unwrap();
        let report = task.await.unwrap().unwrap();
        assert!(report.read_attempts.values().all(|n| *n == 0));
        assert!(report.exchange_attempts.values().all(|n| *n == 0));
    }
}

#[tokio::test]
async fn invalid_debug_fixtures_never_create_runtime_database() {
    for (service, device) in [
        (json!({"running":true,"port":3333}), "bench-probe-01"),
        (json!({"running":"yes"}), "bench-probe-01"),
        (json!({}), "bench-probe-01"),
        (json!({"running":true}), "bench-uart-01"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (paths, _, _) = paths(directory.path(), service, device);
        assert!(matches!(
            PreparedGateway::prepare(&paths, Some(0)).await,
            Err(StartupError::Fixtures | StartupError::Worker)
        ));
        assert_eq!(fs::read_dir(&paths.runtime_dir).unwrap().count(), 0);
    }
}
