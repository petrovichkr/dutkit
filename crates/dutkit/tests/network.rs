use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
    sync::mpsc,
    thread,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dutkit"));
    command
        .env_remove("DUTKIT_TOKEN_FILE")
        .env_remove("DUTKIT_TOKEN");
    command
}
fn credential() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private-token");
    std::fs::write(&path, format!("{TOKEN}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    (dir, path)
}
fn server(
    status: u16,
    body: String,
    headers: &str,
) -> (
    String,
    mpsc::Receiver<String>,
    thread::JoinHandle<TcpListener>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    let headers = headers.to_owned();
    let join = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let count = stream.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                let text = String::from_utf8_lossy(&bytes[..end]);
                let size: usize = text
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .and_then(|s| s.parse().ok())
                    })
                    .unwrap_or(0);
                if bytes.len() >= end + 4 + size {
                    break;
                }
            }
        }
        tx.send(String::from_utf8(bytes).unwrap()).unwrap();
        if status != 0 {
            let response = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
                body.len()
            );
            // A bounded client may close before reading an oversized response.
            let _ = stream.write_all(response.as_bytes());
        }
        listener
    });
    (endpoint, rx, join)
}
fn success(data: Value) -> String {
    json!({"ok":true,"request_id":"r-1","data":data}).to_string()
}
fn run(args: &[&str], status: u16, body: String, headers: &str) -> (Output, String) {
    let (_dir, path) = credential();
    let (endpoint, rx, join) = server(status, body, headers);
    let output = cli()
        .args(["--output", "json", "--endpoint", &endpoint, "--token-file"])
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    let request = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let listener = join.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err(), "client replayed request");
    (output, request)
}
#[test]
fn connect_requires_mcp_not_only_http_health_and_suppresses_mcp_diagnostics() {
    let (_directory, token_file) = credential();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let thread = thread::spawn(move || {
        let health = success(
            json!({"version":"0.1.0","uptime_ms":1,"backend":"mock","devices":0,"ready_adapters":0}),
        );
        for (index, (status, body)) in [
            (200, health),
            (401, format!("untrusted diagnostic {TOKEN}")),
        ]
        .into_iter()
        .enumerate()
        {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with(if index == 0 {
                "GET /api/v1/health "
            } else {
                "POST /mcp "
            }));
            let body_size = request
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|n| n.parse::<usize>().ok())
                })
                .unwrap_or(0);
            assert!(body_size < 8192);
            let mut body_bytes = vec![0; body_size];
            stream.read_exact(&mut body_bytes).unwrap();
            if index == 1 {
                assert_eq!(
                    serde_json::from_slice::<Value>(&body_bytes).unwrap()["method"],
                    "initialize"
                );
            }
            let response = format!(
                "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
        listener
    });
    let output = cli()
        .args([
            "--output",
            "json",
            "--endpoint",
            &endpoint,
            "--timeout",
            "2",
            "--token-file",
        ])
        .arg(token_file)
        .arg("connect")
        .output()
        .unwrap();
    let listener = thread.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert!(
        listener.accept().is_err(),
        "diagnostic must not repeat failed MCP initialization"
    );
    assert_eq!(output.status.code(), Some(5));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!error.contains(TOKEN));
    assert!(!error.contains("untrusted diagnostic"));
}

#[test]
fn status_timeout_bounds_the_whole_diagnostic_not_each_individual_read() {
    let (_directory, token_file) = credential();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let thread = thread::spawn(move || {
        for data in [
            json!({"version":"0.1.0","uptime_ms":1,"backend":"mock","devices":0,"ready_adapters":0}),
            json!([]),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut byte = [0u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                assert!(request.len() < 8192);
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            thread::sleep(std::time::Duration::from_millis(700));
            let body = success(data);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let output = cli()
        .args([
            "--output",
            "json",
            "--endpoint",
            &endpoint,
            "--timeout",
            "1",
            "--token-file",
        ])
        .arg(token_file)
        .arg("status")
        .output()
        .unwrap();
    thread.join().unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains(TOKEN));
}

#[test]
fn routes_methods_query_body_and_authentication() {
    let cases = [
        (
            vec![
                "uart",
                "test-exchange",
                "board",
                "--lease-id",
                "lease-1",
                "--profile",
                "mock-loopback-v1",
                "--idempotency-key",
                "exact-key",
                "--timeout-ms",
                "100",
            ],
            "POST /api/v1/uart/test-exchange HTTP/1.1",
            json!({"job_id":"job-1","owner":"alice","device_id":"board","state":"queued"}),
            Some(
                json!({"device_id":"board","lease_id":"lease-1","test_profile_id":"mock-loopback-v1","idempotency_key":"exact-key","timeout_ms":100}),
            ),
        ),
        (
            vec!["health"],
            "GET /api/v1/health HTTP/1.1",
            json!({"version":"0.1.0","uptime_ms":1,"backend":"mock","devices":0,"ready_adapters":0}),
            None,
        ),
        (
            vec!["devices", "list", "--kind", "uart"],
            "GET /api/v1/devices?kind=uart HTTP/1.1",
            json!([]),
            None,
        ),
        (
            vec!["devices", "get", "board"],
            "GET /api/v1/devices/board HTTP/1.1",
            json!({"device_id":"board","kind":"uart","capabilities":["read_logs"],"availability":"ready","leased":false,"executing":false,"reconciliation_required":false}),
            None,
        ),
        (
            vec!["lease", "acquire", "board"],
            "POST /api/v1/leases HTTP/1.1",
            json!({"lease_id":"lease-1","group_id":"board-group","members":["board","probe"],"expires_in_ms":60000}),
            Some(json!({"device_id":"board","ttl_seconds":60})),
        ),
        (
            vec!["lease", "renew", "lease-1", "--ttl", "15"],
            "POST /api/v1/leases/lease-1/renew HTTP/1.1",
            json!({"lease_id":"lease-1","group_id":"board-group","members":["board","probe"],"expires_in_ms":15000}),
            Some(json!({"ttl_seconds":15})),
        ),
        (
            vec!["lease", "release", "lease-1"],
            "DELETE /api/v1/leases/lease-1 HTTP/1.1",
            json!({}),
            None,
        ),
        (
            vec!["jobs", "status", "job-1"],
            "GET /api/v1/jobs/job-1 HTTP/1.1",
            json!({"job_id":"job-1","owner":"alice","device_id":"board","state":"running"}),
            None,
        ),
        (
            vec!["jobs", "cancel", "job-1"],
            "POST /api/v1/jobs/job-1/cancel HTTP/1.1",
            json!({}),
            None,
        ),
    ];
    for (args, first_line, data, body) in cases {
        let (output, request) = run(&args, 200, success(data.clone()), "");
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        assert!(request.starts_with(first_line), "{request}");
        assert!(
            request
                .to_ascii_lowercase()
                .contains(&format!("authorization: bearer {TOKEN}"))
        );
        if let Some(body) = body {
            assert_eq!(
                serde_json::from_str::<Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap(),
                body
            );
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap()["data"],
            data
        );
    }
}

#[test]
fn stand_routes_use_bearer_auth_and_the_adr_0015_wire_contract() {
    let interfaces = json!([
        {"device_id":"board-uart","kind":"uart","capabilities":["read_logs","uart_stream"]}
    ]);
    let active = json!({
        "lease_id":"stand-lease-7-42", "stand_id":"bench", "state":"active",
        "expires_in_ms":59998, "interfaces":interfaces
    });
    let mut released = active.clone();
    released["state"] = json!("released");
    released["expires_in_ms"] = json!(0);
    let mut minimal_ttl = active.clone();
    minimal_ttl["expires_in_ms"] = json!(14998);
    let mut renewed = active.clone();
    renewed["expires_in_ms"] = json!(599998);
    let cases = [
        (
            &["stands", "list"][..],
            "GET /api/v1/stands",
            None,
            json!([{"stand_id":"bench","state":"available","interfaces":interfaces}]),
        ),
        (
            &["stand", "lease", "acquire", "bench"],
            "POST /api/v1/stand-leases",
            Some(json!({"stand_id":"bench","ttl_seconds":60})),
            active.clone(),
        ),
        (
            &["stand", "lease", "acquire", "bench", "--ttl", "15"],
            "POST /api/v1/stand-leases",
            Some(json!({"stand_id":"bench","ttl_seconds":15})),
            minimal_ttl,
        ),
        (
            &[
                "stand",
                "lease",
                "renew",
                "stand-lease-7-42",
                "--ttl",
                "600",
            ],
            "POST /api/v1/stand-leases/stand-lease-7-42/renew",
            Some(json!({"ttl_seconds":600})),
            renewed,
        ),
        (
            &["stand", "lease", "release", "stand-lease-7-42"],
            "DELETE /api/v1/stand-leases/stand-lease-7-42",
            None,
            released.clone(),
        ),
        (
            &["stand", "lease", "get", "stand-lease-7-42"],
            "GET /api/v1/stand-leases/stand-lease-7-42",
            None,
            released,
        ),
        (
            &["stand", "lease", "current", "bench"],
            "GET /api/v1/stands/bench/lease",
            None,
            json!({"lease":active}),
        ),
        (
            &["stand", "lease", "current", "bench"],
            "GET /api/v1/stands/bench/lease",
            None,
            json!({"lease":null}),
        ),
    ];
    for (args, route, expected_body, data) in cases {
        let response = success(data);
        let (output, request) = run(args, 200, response.clone(), "");
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty());
        let (headers, body) = request.split_once("\r\n\r\n").unwrap();
        assert_eq!(headers.lines().next().unwrap(), format!("{route} HTTP/1.1"));
        assert!(
            headers
                .lines()
                .any(|line| line.eq_ignore_ascii_case(&format!("authorization: bearer {TOKEN}")))
        );
        match expected_body {
            Some(expected) => {
                assert_eq!(serde_json::from_str::<Value>(body).unwrap(), expected);
            }
            None => assert!(body.is_empty(), "{args:?} unexpectedly sent a body"),
        }
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout).unwrap(),
            serde_json::from_str::<Value>(&response).unwrap()
        );
    }
}

#[test]
fn stand_cli_rejects_bad_ids_ttls_and_missing_token_locally() {
    for args in [
        vec!["stand", "lease", "acquire", "../private"],
        vec!["stand", "lease", "acquire", "bench", "--ttl", "14"],
        vec!["stand", "lease", "renew", "l-1"],
        vec!["stand", "lease", "renew", "l-1", "--ttl", "601"],
        vec!["stand", "lease", "release", "../private"],
        vec!["stand", "lease", "get", "../private"],
        vec!["stand", "lease", "current", "../private"],
    ] {
        let output = cli().args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private"));
    }
    let output = cli().args(["stands", "list"]).output().unwrap();
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stdout.is_empty());
}

#[test]
fn stand_lease_errors_use_existing_exit_codes_without_replaying_mutations() {
    for args in [
        &["stand", "lease", "acquire", "bench"][..],
        &["stand", "lease", "renew", "l-1", "--ttl", "60"],
        &["stand", "lease", "release", "l-1"],
    ] {
        let (output, _) = run(args, 0, String::new(), "");
        assert_eq!(output.status.code(), Some(8), "{args:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("OUTCOME_UNKNOWN"));
    }
    for (args, code, status, exit) in [
        (&["stands", "list"][..], "UNAUTHORIZED", 401, 3),
        (&["stand", "lease", "get", "l-1"][..], "FORBIDDEN", 403, 3),
        (&["stand", "lease", "acquire", "bench"][..], "BUSY", 409, 4),
        (&["stand", "lease", "get", "l-1"][..], "NOT_FOUND", 404, 6),
        (
            &["stand", "lease", "release", "l-1"][..],
            "OUTCOME_UNKNOWN",
            503,
            8,
        ),
    ] {
        let error = json!({"ok":false,"request_id":"r-1","error":{
            "code":code,"message":"private message","retryable":false
        }});
        let (output, _) = run(args, status, error.to_string(), "");
        assert_eq!(output.status.code(), Some(exit), "{args:?}");
        let envelope = serde_json::from_slice::<Value>(&output.stdout).unwrap();
        assert_eq!(envelope["ok"], false);
        assert_eq!(envelope["request_id"], "r-1");
        assert_eq!(envelope["error"]["code"], code);
        assert_eq!(envelope["error"]["retryable"], false);
        assert!(!String::from_utf8_lossy(&output.stdout).contains("private message"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("private message"));
    }
}

#[test]
fn stand_outputs_reject_unexpected_private_fields() {
    let private_interface = json!({
        "device_id":"board-uart","kind":"uart","capabilities":[],
        "selector":"/dev/private-device"
    });
    let (output, _) = run(
        &["stands", "list"],
        200,
        success(json!([{"stand_id":"bench","state":"available","interfaces":[private_interface]}])),
        "",
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("/dev/private-device"));

    let (output, _) = run(
        &["stand", "lease", "release", "l-1"],
        200,
        success(json!({})),
        "",
    );
    assert_eq!(output.status.code(), Some(8));
    assert!(output.stdout.is_empty());
}

#[test]
fn stand_current_requires_explicit_null_when_there_is_no_lease() {
    let (output, _) = run(
        &["stand", "lease", "current", "bench"],
        200,
        success(json!({})),
        "",
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

#[test]
fn exchange_lost_response_never_replays_and_missing_key_or_bad_timeout_is_local_error() {
    let args = [
        "uart",
        "test-exchange",
        "board",
        "--lease-id",
        "lease-1",
        "--profile",
        "mock-loopback-v1",
        "--idempotency-key",
        "key",
    ];
    let (output, request) = run(&args, 0, String::new(), "");
    assert_eq!(output.status.code(), Some(8));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("OUTCOME_UNKNOWN"));
    assert_eq!(
        serde_json::from_str::<Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap()["idempotency_key"],
        "key"
    );
    let missing = cli().args(&args[..7]).output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    for timeout in ["99", "5001", "SECRET-ARGUMENT"] {
        let output = cli()
            .args(args)
            .args(["--timeout-ms", timeout])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains(timeout));
    }
}
#[test]
fn lease_scope_is_required_and_strict_for_acquire_and_renew_responses() {
    let valid = json!({"lease_id":"lease-1","group_id":"board-group","members":["board","probe"],"expires_in_ms":60000});
    let mut invalid = Vec::new();
    for field in ["group_id", "members"] {
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove(field);
        invalid.push(missing);
        let mut null = valid.clone();
        null[field] = Value::Null;
        invalid.push(null);
    }
    for (field, value) in [
        ("group_id", json!("../private-group")),
        ("group_id", json!(123)),
        ("members", json!("board")),
        ("members", json!(["board", "../private-member"])),
        ("members", json!(["board", 123])),
        ("selector", json!("/dev/private-device")),
    ] {
        let mut malformed = valid.clone();
        malformed[field] = value;
        invalid.push(malformed);
    }
    for args in [["lease", "acquire", "board"], ["lease", "renew", "lease-1"]] {
        for data in &invalid {
            let (out, _) = run(&args, 200, success(data.clone()), "");
            assert_eq!(out.status.code(), Some(8));
            assert!(out.stdout.is_empty());
            let diagnostic = String::from_utf8_lossy(&out.stderr);
            assert!(diagnostic.contains("OUTCOME_UNKNOWN"));
            assert!(!diagnostic.contains("private-"));
        }
    }
}
#[test]
fn documented_method_and_body_rejections_remain_structured_invalid_arguments() {
    for status in [405, 413] {
        let (out, request) = run(
            &["lease", "acquire", "board"],
            status,
            json!({"ok":false,"request_id":"rejected-1","error":{
                "code":"INVALID_ARGUMENT","message":"untrusted-secret-path","retryable":false
            }})
            .to_string(),
            "",
        );
        assert!(request.starts_with("POST "));
        assert_eq!(
            out.status.code(),
            Some(2),
            "documented HTTP {status} rejection"
        );
        let envelope: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(envelope["error"]["code"], "INVALID_ARGUMENT");
        assert_eq!(envelope["error"]["retryable"], false);
        assert_eq!(envelope["request_id"], "rejected-1");
        assert!(!String::from_utf8_lossy(&out.stdout).contains("untrusted-secret"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("untrusted-secret"));
    }
    for code in ["UNAUTHORIZED", "OUTCOME_UNKNOWN", "TIMEOUT"] {
        let (out, _) = run(
            &["lease", "acquire", "board"],
            413,
            json!({"ok":false,"request_id":"mismatched-1","error":{
                "code":code,"message":"untrusted-secret","retryable":false
            }})
            .to_string(),
            "",
        );
        assert_eq!(out.status.code(), Some(8));
        assert!(
            out.stdout.is_empty(),
            "other status/code mismatches must remain invalid"
        );
    }
}

#[test]
fn errors_use_domain_codes_not_just_http_status_and_never_server_messages() {
    for (code, status, exit) in [
        ("UNAUTHORIZED", 401, 3),
        ("FORBIDDEN", 403, 3),
        ("BUSY", 409, 4),
        ("LEASE_EXPIRED", 409, 4),
        ("TIMEOUT", 504, 5),
        ("DEVICE_OFFLINE", 503, 5),
        ("NOT_FOUND", 404, 6),
        ("APPROVAL_REQUIRED", 403, 7),
        ("OUTCOME_UNKNOWN", 503, 8),
        ("INVALID_ARGUMENT", 400, 2),
        ("RATE_LIMITED", 429, 1),
        ("IDENTITY_CHANGED", 409, 1),
    ] {
        let (out, _) = run(&["health"], status, json!({"ok":false,"request_id":"r-1","error":{"code":code,"message":"secret-server-path-and-token","retryable":false}}).to_string(), "");
        assert_eq!(out.status.code(), Some(exit), "{code}");
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stdout).unwrap()["error"]["code"],
            code
        );
        assert!(!String::from_utf8_lossy(&out.stdout).contains("secret-server"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("secret-server"));
    }
}
#[test]
fn malformed_responses_redirects_and_lost_mutation_responses_are_not_replayed() {
    for (status, body, headers) in [
        (200, "<html>secret-token</html>".to_owned(), ""),
        (
            302,
            success(json!({})),
            "Location: http://127.0.0.1:1/leak\r\n",
        ),
        (0, String::new(), ""),
        (200, success(json!({"unexpected":"secret-token"})), ""),
    ] {
        let (out, _) = run(&["lease", "release", "l-1"], status, body, headers);
        assert_eq!(out.status.code(), Some(8));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("OUTCOME_UNKNOWN"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("secret-token"));
    }
    let (out, _) = run(&["health"], 200, success(json!({})), "");
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let (out, _) = run(
        &["health"],
        500,
        success(
            json!({"version":"0.1","uptime_ms":0,"backend":"mock","devices":0,"ready_adapters":0}),
        ),
        "",
    );
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
}

#[test]
fn canonical_mutation_deadline_is_structured_unknown_without_replay() {
    for (args, method) in [
        (["lease", "acquire", "board"], "POST"),
        (["lease", "release", "lease-1"], "DELETE"),
    ] {
        let (out, request) = run(
            &args,
            503,
            json!({"ok":false,"request_id":"deadline-1","error":{
                "code":"OUTCOME_UNKNOWN","message":"untrusted-secret","retryable":false
            }})
            .to_string(),
            "",
        );
        assert!(request.starts_with(&format!("{method} ")));
        assert_eq!(out.status.code(), Some(8));
        let body: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(body["request_id"], "deadline-1");
        assert_eq!(body["ok"], false);
        assert_eq!(body["error"]["code"], "OUTCOME_UNKNOWN");
        assert_eq!(body["error"]["retryable"], false);
        assert!(!String::from_utf8_lossy(&out.stdout).contains("untrusted-secret"));
        assert!(!String::from_utf8_lossy(&out.stderr).contains("untrusted-secret"));
    }
}
#[test]
fn local_validation_is_strict_and_secret_safe() {
    for args in [
        vec!["--endpoint", "https://127.0.0.1", "health"],
        vec!["--endpoint", "http://example.org", "health"],
        vec!["--endpoint", "http://user:secret@localhost", "health"],
        vec!["--endpoint", "http://localhost/api/v1", "health"],
        vec!["--endpoint", "http://localhost?x=secret", "health"],
        vec!["--endpoint", "http://localhost#secret", "health"],
        vec!["--timeout", "0", "health"],
        vec!["--timeout", "601", "health"],
        vec!["lease", "acquire", "x", "--ttl", "14"],
        vec!["lease", "renew", "x", "--ttl", "601"],
        vec!["devices", "get", "../secret"],
        vec!["--token", "secret", "health"],
    ] {
        let out = cli().args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("secret"));
    }
    let out = cli()
        .env("DUTKIT_TOKEN", TOKEN)
        .arg("health")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let (_dir, path) = credential();
    for content in [
        "A".repeat(64),
        "a".repeat(63),
        "a".repeat(129),
        format!("{TOKEN}\n\n"),
    ] {
        std::fs::write(&path, content).unwrap();
        let out = cli()
            .arg("--token-file")
            .arg(&path)
            .arg("health")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(3));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("private-token"));
    }
}
#[test]
fn credentials_permissions_symlinks_and_conflicting_sources_fail_closed() {
    let (dir, path) = credential();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let out = cli()
        .arg("--token-file")
        .arg(&path)
        .arg("health")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    let out = cli()
        .arg("--token-file")
        .arg(link)
        .arg("health")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    let out = cli()
        .env("DUTKIT_TOKEN_FILE", dir.path().join("other"))
        .arg("--token-file")
        .arg(path)
        .arg("health")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
#[test]
fn token_file_environment_is_supported_and_proxy_is_disabled() {
    let (_dir, path) = credential();
    let (endpoint, rx, join) = server(200, success(json!([])), "");
    let out = cli()
        .env("DUTKIT_TOKEN_FILE", path)
        .env("http_proxy", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "")
        .args([
            "--endpoint",
            &endpoint,
            "devices",
            "list",
            "--output",
            "json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        rx.recv()
            .unwrap()
            .starts_with("GET /api/v1/devices HTTP/1.1")
    );
    let listener = join.join().unwrap();
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err(), "client replayed request");
}

#[test]
fn typed_envelopes_status_mismatches_and_credential_reflection_are_rejected() {
    let health =
        json!({"version":"0.1.0","uptime_ms":1,"backend":"mock","devices":0,"ready_adapters":0});
    for (status, body) in [
        (200,json!({"ok":true,"request_id":"r-1","data":health,"unknown":true}).to_string()),
        (200,json!({"ok":false,"request_id":"r-1","error":{"code":"BUSY","message":"untrusted","retryable":false}}).to_string()),
        (401,json!({"ok":false,"request_id":"r-1","error":{"code":"NOT_FOUND","message":"untrusted","retryable":false}}).to_string()),
        (401,json!({"ok":false,"request_id":"r-1","error":{"code":"UNAUTHORIZED","message":"untrusted","retryable":true}}).to_string()),
        (200,json!({"ok":true,"request_id":"r-1","data":{"version":TOKEN,"uptime_ms":0,"backend":"mock","devices":0,"ready_adapters":0}}).to_string()),
        (200,"x".repeat(1_048_577)),
        (200,"{\"ok\":true,\"ok\":true,\"request_id\":\"r-1\",\"data\":{}}".into()),
    ] {
        let (out, _) = run(&["health"],status,body,"");
        assert_eq!(out.status.code(),Some(1));
        assert!(out.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&out.stderr).contains(TOKEN));
    }
}

#[test]
fn timeout_and_interrupt_after_admission_report_unknown_without_replay() {
    for interrupt in [false, true] {
        let (_dir, path) = credential();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let child = cli()
            .args([
                "--endpoint",
                &endpoint,
                "--timeout",
                "1",
                "--output",
                "json",
                "--token-file",
            ])
            .arg(path)
            .args(["lease", "release", "l-1"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        let mut bytes = [0; 4096];
        assert!(stream.read(&mut bytes).unwrap() > 0);
        if interrupt {
            let status = Command::new("kill")
                .args(["-INT", &child.id().to_string()])
                .status()
                .unwrap();
            assert!(status.success());
        }
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(8));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("OUTCOME_UNKNOWN"));
        listener.set_nonblocking(true).unwrap();
        assert!(listener.accept().is_err(), "client replayed request");
    }
}
