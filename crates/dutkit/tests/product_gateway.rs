//! Actual product gateway + protected file authority + CLI processes + official
//! MCP SDK. No synthetic authentication/router, alternate server or hardware.
#![cfg(target_os = "linux")]

use dutkit_protocol::{ApiResponse, Id, LeaseOutput};
use dutkitd::{
    auth_file::{BearerRole, CredentialFile},
    server::{GatewayServer, ServerError},
    startup::StartupPaths,
    worker::WorkerReport,
};
use rmcp::{
    ClientLifecycleMode, ClientServiceExt, RoleClient,
    model::{CallToolRequestParams, ClientConfig, ProtocolVersion},
    service::RunningService,
    transport::{
        StreamableHttpClientTransport, streamable_http_client::StreamableHttpClientTransportConfig,
    },
};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tokio::sync::oneshot;

type Sdk = RunningService<RoleClient, ClientConfig>;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_manages_stand_lease_through_the_product_gateway() {
    let fixture = Fixture::new();
    let mut config = fs::read_to_string(&fixture.paths.config)
        .unwrap()
        .replace("schema_version = 1", "schema_version = 2");
    config.push_str(
        r#"
[[stands]]
id = "bench"
physical_resource_groups = ["bench-board-01", "bench-usb-01"]
"#,
    );
    private_file(&fixture.paths.config, config.as_bytes());
    let mut gateway = Gateway::start(&fixture).await;

    let listed = gateway.cli(&fixture, 0, &["stands", "list"]).await;
    let stand = &listed.success()["data"][0];
    assert_eq!(stand["stand_id"], "bench");
    assert_eq!(stand["state"], "available");
    assert_eq!(stand["interfaces"].as_array().unwrap().len(), 3);

    let acquired = gateway
        .cli(
            &fixture,
            0,
            &["stand", "lease", "acquire", "bench", "--ttl", "15"],
        )
        .await;
    let lease = &acquired.success()["data"];
    let lease_id = lease["lease_id"].as_str().unwrap();
    assert_eq!(lease["state"], "active");
    assert_eq!(lease["interfaces"], stand["interfaces"]);
    gateway
        .cli(&fixture, 1, &["stand", "lease", "acquire", "bench"])
        .await
        .error(4, "BUSY");
    gateway
        .cli(&fixture, 1, &["stand", "lease", "get", lease_id])
        .await
        .error(3, "FORBIDDEN");
    let other = gateway
        .cli(&fixture, 1, &["stand", "lease", "current", "bench"])
        .await;
    assert_eq!(other.success()["data"], json!({"lease":null}));

    let renewed = gateway
        .cli(
            &fixture,
            0,
            &["stand", "lease", "renew", lease_id, "--ttl", "60"],
        )
        .await;
    let remaining = renewed.success()["data"]["expires_in_ms"].as_u64().unwrap();
    assert!((15_001..=60_000).contains(&remaining));
    let current = gateway
        .cli(&fixture, 0, &["stand", "lease", "current", "bench"])
        .await;
    assert_eq!(current.success()["data"]["lease"]["lease_id"], lease_id);

    let released = gateway
        .cli(&fixture, 0, &["stand", "lease", "release", lease_id])
        .await;
    let released = &released.success()["data"];
    assert_eq!(released["state"], "released");
    assert_eq!(released["expires_in_ms"], 0);
    let looked_up = gateway
        .cli(&fixture, 0, &["stand", "lease", "get", lease_id])
        .await;
    assert_eq!(&looked_up.success()["data"], released);
    let current = gateway
        .cli(&fixture, 0, &["stand", "lease", "current", "bench"])
        .await;
    assert_eq!(current.success()["data"], json!({"lease":null}));
    gateway
        .cli(&fixture, 1, &["stand", "lease", "acquire", "bench"])
        .await
        .success();

    gateway.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_connect_and_status_check_actual_gateway_without_leases_io_or_profile_writes() {
    let fixture = Fixture::new();
    let mut gateway = Gateway::start(&fixture).await;
    let connected = gateway.cli(&fixture, 0, &["connect"]).await;
    let connected = &connected.success()["data"];
    assert_eq!(connected["mcp_compatible"], true);
    assert_eq!(connected["tool_count"], 11);
    assert_eq!(connected["profile_written"], false);
    assert_eq!(connected["hardware_verified"], false);
    let profile = &connected["profile_plans"]["opencode"]["configuration"];
    assert_eq!(profile["$schema"], "https://opencode.ai/config.json");
    assert_eq!(
        profile["mcp"]["servers"]["dutkit"]["url"],
        format!("{}/mcp", gateway.base)
    );
    assert_eq!(
        profile["mcp"]["servers"]["dutkit"]["headers"]["Authorization"],
        "Bearer {env:DUTKIT_MCP_BEARER}"
    );
    assert_eq!(profile["mcp"]["servers"]["dutkit"]["oauth"], false);
    assert!(
        profile.get("permissions").is_none(),
        "profile proposal must not grant blanket tool permissions"
    );
    let codex = connected["profile_plans"]["codex"]["contents"]
        .as_str()
        .unwrap();
    assert!(codex.contains("[mcp_servers.dutkit]"));
    assert!(codex.contains("bearer_token_env_var = \"DUTKIT_MCP_BEARER\""));
    let topology = fixture._directory.path().join("topology.toml");
    private_file(
        &topology,
        include_bytes!("../../../config/topology.example.toml"),
    );
    let diagnosed = gateway
        .cli(
            &fixture,
            0,
            &[
                "doctor",
                "--topology",
                topology.to_str().unwrap(),
                "--host",
                "compute",
                "--gateway",
            ],
        )
        .await;
    let diagnosed = &diagnosed.success()["data"];
    assert_eq!(diagnosed["scope"], "plan_and_gateway_diagnostics");
    assert_eq!(diagnosed["operational_health_verified"], false);
    let checks = diagnosed["checks"].as_array().unwrap();
    for required in ["api_health", "mcp_catalog", "authorized_inventory"] {
        assert!(
            checks
                .iter()
                .any(|check| check["id"] == required && check["status"] == "pass")
        );
    }
    assert!(
        checks
            .iter()
            .any(|check| check["id"] == "hardware" && check["status"] == "skipped")
    );
    let status = gateway.cli(&fixture, 0, &["status"]).await;
    let status = &status.success()["data"];
    assert_eq!(status["backend"], "mock");
    assert_eq!(status["devices"].as_array().unwrap().len(), 3);
    assert_eq!(status["transport_service_verified"], false);
    assert_eq!(status["hardware_verified"], false);
    assert!(
        status["devices"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["leased"] == false)
    );
    let revoked = fs::read(&fixture.paths.credentials).unwrap();
    let mut credentials = CredentialFile::parse(&revoked).unwrap();
    credentials.revoke(&id("alice-key")).unwrap();
    private_file(&fixture.paths.credentials, &credentials.to_json().unwrap());
    gateway
        .cli(&fixture, 0, &["connect"])
        .await
        .error(3, "UNAUTHORIZED");
    gateway
        .cli(&fixture, 0, &["status"])
        .await
        .error(3, "UNAUTHORIZED");
    let report = gateway.shutdown().await;
    assert!(report.read_attempts.values().all(|count| *count == 0));
    assert!(report.exchange_attempts.values().all(|count| *count == 0));
    assert!(!fixture._directory.path().join("opencode.json").exists());
    assert!(!fixture._directory.path().join("config.toml").exists());
}

async fn terminal_job(sdk: &Sdk, job: &str) -> Value {
    // Normal bounded job polling, not retrying an exchange or hiding failures.
    for _ in 0..128 {
        let response = call(sdk, "job_status", json!({"job_id":job})).await;
        assert_eq!(response["ok"], true);
        if response["data"]["state"] != "queued" && response["data"]["state"] != "running" {
            return response;
        }
        tokio::task::yield_now().await;
    }
    panic!("bounded immediate mock job did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_and_mcp_exchange_same_key_share_one_job_and_one_fixed_dispatch() {
    for legacy in [false, true] {
        exchange_acceptance(legacy).await;
    }
}

async fn exchange_acceptance(legacy: bool) {
    let fixture = Fixture::new();
    private_file(&fixture.paths.fixtures, &serde_json::to_vec(&json!({"schema_version":1,"devices":[
        {"device_id":"bench-uart-01","identity":"mock-uart","bytes":[],"test_profiles":["mock-loopback-v1"]},
        {"device_id":"bench-probe-01","identity":"mock-probe","bytes":[]},
        {"device_id":"bench-usb-01","identity":"mock-usb","bytes":[]}
    ]})).unwrap());
    let mut gateway = Gateway::start(&fixture).await;
    let alice = gateway.sdk(&fixture.tokens[0], legacy).await;
    let bob = gateway.sdk(&fixture.tokens[1], legacy).await;
    let acquired = gateway
        .cli(&fixture, 0, &["lease", "acquire", "bench-uart-01"])
        .await;
    let lease = acquired.success()["data"]["lease_id"].as_str().unwrap();
    let args = json!({"device_id":"bench-uart-01","lease_id":lease,"test_profile_id":"mock-loopback-v1","timeout_ms":1000,"idempotency_key":"same-key"});
    let cli_args = [
        "uart",
        "test-exchange",
        "bench-uart-01",
        "--lease-id",
        lease,
        "--profile",
        "mock-loopback-v1",
        "--idempotency-key",
        "same-key",
        "--timeout-ms",
        "1000",
    ];
    let (cli, mcp) = tokio::join!(
        gateway.cli(&fixture, 0, &cli_args),
        call(&alice, "uart_test_exchange", args.clone()),
    );
    let job = cli.success()["data"]["job_id"].as_str().unwrap();
    assert_eq!(mcp["data"]["job_id"], job);
    assert_eq!(
        terminal_job(&alice, job).await["data"]["state"],
        "succeeded"
    );
    assert_eq!(
        call(&bob, "job_status", json!({"job_id":job})).await["error"]["code"],
        "FORBIDDEN"
    );
    assert_eq!(
        call(&bob, "uart_test_exchange", args.clone()).await["error"]["code"],
        "FORBIDDEN"
    );
    let mut changed = args.clone();
    changed["timeout_ms"] = json!(1001);
    assert_eq!(
        call(&alice, "uart_test_exchange", changed).await["error"]["code"],
        "INVALID_ARGUMENT"
    );
    for field in ["owner", "bytes", "command", "path"] {
        let mut bad = args.clone();
        bad[field] = json!("forbidden");
        assert_eq!(
            call(&alice, "uart_test_exchange", bad).await["error"]["code"],
            "INVALID_ARGUMENT"
        );
    }
    gateway
        .cli(&fixture, 0, &["lease", "release", lease])
        .await
        .success();
    // An expired/released original lease may still resolve its existing job;
    // deduplication never authorizes fresh I/O or creates a new job.
    assert_eq!(
        call(&alice, "uart_test_exchange", args.clone()).await["data"]["job_id"],
        job
    );
    let acquired = gateway
        .cli(&fixture, 1, &["lease", "acquire", "bench-uart-01"])
        .await;
    let mut bob_args = args;
    bob_args["lease_id"] = acquired.success()["data"]["lease_id"].clone();
    let bob_job = call(&bob, "uart_test_exchange", bob_args).await;
    assert_eq!(bob_job["ok"], true);
    let bob_id = bob_job["data"]["job_id"].as_str().unwrap();
    assert_ne!(bob_id, job);
    assert_eq!(
        terminal_job(&bob, bob_id).await["data"]["state"],
        "succeeded"
    );
    alice.cancel().await.unwrap();
    bob.cancel().await.unwrap();
    let report = gateway.shutdown().await;
    assert_eq!(report.exchange_attempts["bench-uart-01"], 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_http_and_mcp_share_binary_lease_private_mock_logs() {
    for legacy in [false, true] {
        let fixture = Fixture::new();
        private_file(
            &fixture.paths.fixtures,
            &serde_json::to_vec(&json!({"schema_version":1,"devices":[
                {"device_id":"bench-uart-01","identity":"mock-uart","bytes":[0,255,226,130,172]},
                {"device_id":"bench-probe-01","identity":"mock-probe","bytes":[]},
                {"device_id":"bench-usb-01","identity":"mock-usb","bytes":[]}
            ]}))
            .unwrap(),
        );
        let mut gateway = Gateway::start(&fixture).await;
        let alice = gateway.sdk(&fixture.tokens[0], legacy).await;
        let bob = gateway.sdk(&fixture.tokens[1], legacy).await;
        let tools = alice.list_all_tools().await.unwrap();
        assert!(tools.iter().any(|tool| tool.name == "uart_read_logs"));
        let acquired = gateway
            .cli(&fixture, 0, &["lease", "acquire", "bench-uart-01"])
            .await;
        let lease = acquired.success()["data"]["lease_id"].as_str().unwrap();
        let first = gateway
            .cli(
                &fixture,
                0,
                &[
                    "uart",
                    "logs",
                    "bench-uart-01",
                    "--lease",
                    lease,
                    "--limit",
                    "3",
                ],
            )
            .await;
        let output: dutkit_protocol::ReadLogsOutput =
            serde_json::from_value(first.success()["data"].clone()).unwrap();
        assert_eq!(output.data_base64, "AP/i");
        assert!(output.untrusted);
        let args = json!({"device_id":"bench-uart-01","lease_id":lease,"cursor":output.next_cursor,"limit_bytes":3});
        let second = call(&alice, "uart_read_logs", args.clone()).await;
        assert_eq!(second["data"]["data_base64"], "gqw=");
        assert_eq!(second["data"]["untrusted"], true);
        assert_eq!(
            call(&bob, "uart_read_logs", args.clone()).await["error"]["code"],
            "FORBIDDEN"
        );
        for field in ["owner", "role", "extra"] {
            let mut invalid = args.clone();
            invalid[field] = json!("alice");
            assert_eq!(
                call(&alice, "uart_read_logs", invalid).await["error"]["code"],
                "INVALID_ARGUMENT"
            );
        }
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let url = format!("{}/api/v1/devices/bench-uart-01/logs", gateway.base);
        let direct = http
            .get(format!(
                "{url}?lease_id={lease}&cursor={}&limit_bytes=3",
                output.next_cursor.as_str()
            ))
            .bearer_auth(&fixture.tokens[0])
            .send()
            .await
            .unwrap();
        assert_eq!(direct.status(), 200);
        assert_eq!(
            direct.json::<Value>().await.unwrap()["data"],
            second["data"]
        );
        assert_eq!(
            http.get(format!("{url}?lease_id={lease}"))
                .send()
                .await
                .unwrap()
                .status(),
            401
        );
        assert_eq!(
            http.get(format!("{url}?lease_id={lease}&owner=alice"))
                .bearer_auth(&fixture.tokens[0])
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        assert_eq!(
            http.get(format!("{url}?lease_id={lease}&limit_bytes=0"))
                .bearer_auth(&fixture.tokens[0])
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
        gateway
            .cli(&fixture, 0, &["lease", "renew", lease])
            .await
            .success();
        assert_eq!(
            call(&alice, "uart_read_logs", args.clone()).await["data"],
            second["data"]
        );
        gateway
            .cli(&fixture, 0, &["lease", "release", lease])
            .await
            .success();
        let acquired = gateway
            .cli(&fixture, 0, &["lease", "acquire", "bench-uart-01"])
            .await;
        let new_lease = acquired.success()["data"]["lease_id"].as_str().unwrap();
        let mut foreign = args;
        foreign["lease_id"] = json!(new_lease);
        assert_eq!(
            call(&alice, "uart_read_logs", foreign).await["error"]["code"],
            "INVALID_ARGUMENT"
        );
        let empty = gateway
            .cli(
                &fixture,
                0,
                &["uart", "logs", "bench-uart-01", "--lease", new_lease],
            )
            .await;
        assert_eq!(empty.success()["data"]["data_base64"], "");
        alice.cancel().await.unwrap();
        bob.cancel().await.unwrap();
        gateway.shutdown().await;
    }
}

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}

fn private_file(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

struct Fixture {
    // Kept alive through SDK cancellation and gateway/worker shutdown.
    _directory: tempfile::TempDir,
    paths: StartupPaths,
    tokens: [String; 2],
    token_files: [PathBuf; 2],
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let paths = StartupPaths {
            config: directory.path().join("lab.toml"),
            runtime_dir: directory.path().join("runtime"),
            credentials: directory.path().join("credentials.json"),
            fixtures: directory.path().join("fixtures.json"),
        };
        fs::create_dir(&paths.runtime_dir).unwrap();
        fs::set_permissions(&paths.runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
        private_file(
            &paths.config,
            include_bytes!("../../../config/lab.example.toml"),
        );
        private_file(
            &paths.fixtures,
            &serde_json::to_vec(&json!({"schema_version":1,"devices":[
                {"device_id":"bench-uart-01","identity":"mock-uart","bytes":[]},
                {"device_id":"bench-probe-01","identity":"mock-probe","bytes":[]},
                {"device_id":"bench-usb-01","identity":"mock-usb","bytes":[]}
            ]}))
            .unwrap(),
        );
        let mut credentials = CredentialFile::default();
        let tokens = ["alice", "bob"].map(|principal| {
            credentials
                .issue(
                    id(&format!("{principal}-key")),
                    id(principal),
                    BearerRole::Tester,
                )
                .unwrap()
                .expose_secret()
                .to_owned()
        });
        private_file(&paths.credentials, &credentials.to_json().unwrap());
        let token_files = [
            directory.path().join("alice.token"),
            directory.path().join("bob.token"),
        ];
        for (path, token) in token_files.iter().zip(&tokens) {
            private_file(path, token.as_bytes());
        }
        Self {
            _directory: directory,
            paths,
            tokens,
            token_files,
        }
    }
}

struct Gateway {
    base: String,
    stop: Option<oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<Result<WorkerReport, ServerError>>>,
}

impl Gateway {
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

    async fn sdk(&self, token: &str, legacy: bool) -> Sdk {
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();
        let config = StreamableHttpClientTransportConfig::with_uri(format!("{}/mcp", self.base))
            .auth_header(token.to_owned())
            .reinit_on_expired_session(false);
        let transport = StreamableHttpClientTransport::with_client(http, config);
        let lifecycle = if legacy {
            ClientLifecycleMode::Initialize
        } else {
            ClientLifecycleMode::Discover {
                preferred_versions: vec![ProtocolVersion::V_2026_07_28],
            }
        };
        tokio::time::timeout(
            Duration::from_secs(5),
            ClientConfig::default().serve_with_lifecycle(transport, lifecycle),
        )
        .await
        .unwrap()
        .unwrap()
    }

    async fn cli(&self, fixture: &Fixture, actor: usize, args: &[&str]) -> CliResult {
        let base = self.base.clone();
        let token_file = fixture.token_files[actor].clone();
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let output = tokio::task::spawn_blocking(move || {
            Command::new(env!("CARGO_BIN_EXE_dutkit"))
                .env_remove("DUTKIT_TOKEN_FILE")
                .env_remove("DUTKIT_TOKEN")
                .args([
                    "--endpoint",
                    &base,
                    "--timeout",
                    "5",
                    "--output",
                    "json",
                    "--token-file",
                ])
                .arg(token_file)
                .args(args)
                .output()
                .unwrap()
        })
        .await
        .unwrap();
        for token in &fixture.tokens {
            assert!(
                !String::from_utf8_lossy(&output.stdout).contains(token),
                "credential reflected in stdout"
            );
            assert!(
                !String::from_utf8_lossy(&output.stderr).contains(token),
                "credential reflected in stderr"
            );
        }
        let exit = output.status.code().expect("CLI terminated normally");
        if exit == 0 {
            assert!(output.stderr.is_empty());
        }
        let envelope = if output.stdout.is_empty() {
            None
        } else {
            let value: Value = serde_json::from_slice(&output.stdout).unwrap();
            serde_json::from_value::<ApiResponse<Value>>(value.clone()).unwrap();
            Some(value)
        };
        CliResult { exit, envelope }
    }

    async fn shutdown(&mut self) -> WorkerReport {
        self.stop.take().unwrap().send(()).unwrap();
        let report = tokio::time::timeout(Duration::from_secs(5), self.task.take().unwrap())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(report.read_attempts.values().all(|count| *count == 0));
        report
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        // Also request graceful teardown during unwinding. The normal path
        // awaits completion before dropping the private filesystem owner.
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

struct CliResult {
    exit: i32,
    envelope: Option<Value>,
}

impl CliResult {
    fn response(&self) -> &Value {
        self.envelope.as_ref().expect("validated JSON response")
    }
    fn success(&self) -> &Value {
        assert_eq!(self.exit, 0);
        assert_eq!(self.response()["ok"], true);
        self.response()
    }
    fn error(&self, exit: i32, code: &str) {
        assert_eq!(self.exit, exit);
        assert_eq!(self.response()["ok"], false);
        assert_eq!(self.response()["error"]["code"], code);
    }
}

async fn call(sdk: &Sdk, name: &str, arguments: Value) -> Value {
    let response = tokio::time::timeout(
        Duration::from_secs(5),
        sdk.call_tool(
            CallToolRequestParams::new(name.to_owned())
                .with_arguments(arguments.as_object().unwrap().clone()),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    let value = response.structured_content.unwrap();
    serde_json::from_value::<ApiResponse<Value>>(value.clone()).unwrap();
    assert_eq!(response.is_error.unwrap_or(false), value["ok"] == false);
    value
}

fn lease(response: &Value, group: &str, members: &[&str]) -> String {
    assert_eq!(response["ok"], true);
    let scope: LeaseOutput = serde_json::from_value(response["data"].clone()).unwrap();
    assert_eq!(scope.group_id.as_str(), group);
    let mut actual: Vec<&str> = scope.members.iter().map(Id::as_str).collect();
    let mut expected = members.to_vec();
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    assert!(scope.expires_in_ms > 0 && scope.expires_in_ms <= 60_000);
    scope.lease_id.as_str().to_owned()
}

async fn cross_client_acceptance(legacy: bool) {
    let fixture = Fixture::new();
    let mut gateway = Gateway::start(&fixture).await;
    let alice = gateway.sdk(&fixture.tokens[0], legacy).await;
    let bob = gateway.sdk(&fixture.tokens[1], legacy).await;
    assert_eq!(
        call(&alice, "lab_health", json!({})).await["data"]["backend"],
        "mock"
    );
    gateway.cli(&fixture, 0, &["health"]).await.success();

    // Both clients run concurrently against the real credential reload path.
    // Either may win, but there must be exactly one success and one core BUSY.
    let (cli, mcp) = tokio::join!(
        gateway.cli(&fixture, 0, &["lease", "acquire", "bench-uart-01"]),
        call(&bob, "lab_acquire", json!({"device_id":"bench-probe-01"})),
    );
    assert_eq!(
        usize::from(cli.exit == 0) + usize::from(mcp["ok"] == true),
        1
    );
    let cli_won = cli.exit == 0;
    let winner = if cli_won {
        assert_eq!(mcp["error"]["code"], "BUSY");
        cli.success()
    } else {
        cli.error(4, "BUSY");
        &mcp
    };
    let board = lease(
        winner,
        "bench-board-01",
        &["bench-uart-01", "bench-probe-01"],
    );

    // Holding the board does not lock the independent physical group.
    let usb = gateway
        .cli(&fixture, 0, &["lease", "acquire", "bench-usb-01"])
        .await;
    let usb_id = lease(usb.success(), "bench-usb-01", &["bench-usb-01"]);
    gateway
        .cli(&fixture, 0, &["lease", "release", &usb_id])
        .await
        .success();

    if cli_won {
        assert_eq!(
            call(&bob, "lab_release", json!({"lease_id":board})).await["error"]["code"],
            "FORBIDDEN"
        );
        gateway
            .cli(&fixture, 0, &["lease", "release", &board])
            .await
            .success();
    } else {
        gateway
            .cli(&fixture, 0, &["lease", "release", &board])
            .await
            .error(3, "FORBIDDEN");
        assert_eq!(
            call(&bob, "lab_release", json!({"lease_id":board})).await["ok"],
            true
        );
    }

    // Deterministically prove both conflict directions, including ownership and
    // swapped principals; no lucky race winner can leave a direction untested.
    let mcp_first = call(&bob, "lab_acquire", json!({"device_id":"bench-probe-01"})).await;
    let board = lease(
        &mcp_first,
        "bench-board-01",
        &["bench-uart-01", "bench-probe-01"],
    );
    gateway
        .cli(&fixture, 0, &["lease", "acquire", "bench-uart-01"])
        .await
        .error(4, "BUSY");
    gateway
        .cli(&fixture, 0, &["lease", "release", &board])
        .await
        .error(3, "FORBIDDEN");
    assert_eq!(
        call(&bob, "lab_release", json!({"lease_id":board})).await["ok"],
        true
    );

    let cli_first = gateway
        .cli(&fixture, 1, &["lease", "acquire", "bench-uart-01"])
        .await;
    let board = lease(
        cli_first.success(),
        "bench-board-01",
        &["bench-uart-01", "bench-probe-01"],
    );
    assert_eq!(
        call(&alice, "lab_acquire", json!({"device_id":"bench-probe-01"})).await["error"]["code"],
        "BUSY"
    );
    assert_eq!(
        call(&alice, "lab_release", json!({"lease_id":board})).await["error"]["code"],
        "FORBIDDEN"
    );
    gateway
        .cli(&fixture, 1, &["lease", "release", &board])
        .await
        .success();

    // Strict inputs stay failures, not an accepted owner assertion or an
    // implicitly defaulted/out-of-range TTL. No business rules live in the test.
    for ttl in ["14", "601"] {
        let invalid = gateway
            .cli(
                &fixture,
                0,
                &["lease", "acquire", "bench-uart-01", "--ttl", ttl],
            )
            .await;
        assert_eq!(invalid.exit, 2);
        assert!(invalid.envelope.is_none());
        assert_eq!(
            call(
                &alice,
                "lab_acquire",
                json!({"device_id":"bench-uart-01","ttl_seconds":ttl.parse::<u64>().unwrap()})
            )
            .await["error"]["code"],
            "INVALID_ARGUMENT"
        );
    }
    assert_eq!(
        call(
            &alice,
            "lab_acquire",
            json!({"device_id":"bench-uart-01","owner":"bob"})
        )
        .await["error"]["code"],
        "INVALID_ARGUMENT"
    );
    gateway
        .cli(&fixture, 0, &["devices", "get", "unknown"])
        .await
        .error(6, "NOT_FOUND");
    assert_eq!(
        call(&bob, "lab_get_device", json!({"device_id":"unknown"})).await["error"]["code"],
        "NOT_FOUND"
    );

    tokio::time::timeout(Duration::from_secs(5), alice.cancel())
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), bob.cancel())
        .await
        .unwrap()
        .unwrap();
    gateway.shutdown().await;
}

#[tokio::test]
async fn cli_and_official_sdk_initialize_share_product_gateway_group_leases() {
    cross_client_acceptance(true).await;
}

#[tokio::test]
async fn cli_and_official_sdk_discover_share_product_gateway_group_leases() {
    cross_client_acceptance(false).await;
}
