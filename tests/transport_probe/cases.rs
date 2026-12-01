use super::fixture::{Fixture, sdk_call};
use dutkit_core::policy::Role;
use reqwest::{Method, StatusCode};
use rmcp::model::ReadResourceRequestParams;
use serde_json::{Value, json};

fn acquire(device: &str) -> Value {
    json!({"device_id":device,"ttl_seconds":15})
}
fn assert_error(value: &Value, code: &str) {
    assert_eq!(value["ok"], false);
    assert_eq!(value["error"]["code"], code);
    assert_eq!(value["error"]["retryable"], false);
}

#[tokio::test]
async fn http_and_sdk_share_inventory_and_group_conflict_in_both_directions() {
    let fixture = Fixture::start().await;
    let sdk = fixture.sdk("alice").await;
    let http_inventory = fixture.http("alice", "lab_list_devices", json!({})).await;
    let mcp_inventory = sdk_call(&sdk, "lab_list_devices", json!({})).await;
    assert_eq!(http_inventory["data"], mcp_inventory["data"]);
    assert_ne!(http_inventory["request_id"], mcp_inventory["request_id"]);
    assert_eq!(mcp_inventory["data"].as_array().unwrap().len(), 3);
    // This checks a held-group conflict, not timing-dependent authority admission.
    let winner = fixture
        .http("alice", "lab_acquire", acquire("bench-uart-01"))
        .await;
    assert_eq!(winner["ok"], true);
    let loser = sdk_call(&sdk, "lab_acquire", acquire("bench-probe-01")).await;
    assert_error(&loser, "BUSY");
    // Exactly two explicit handler calls: no SDK/recovery replay.
    assert_eq!(fixture.dispatches("lab_acquire"), 2);
    let independent = sdk_call(&sdk, "lab_acquire", acquire("bench-usb-01")).await;
    assert_eq!(independent["ok"], true);
    let lease = winner["data"]["lease_id"].clone();
    let renew = sdk_call(
        &sdk,
        "lab_renew",
        json!({"lease_id":lease,"ttl_seconds":30}),
    )
    .await;
    assert_eq!(renew["ok"], true);
    let release = fixture
        .http("alice", "lab_release", json!({"lease_id":lease}))
        .await;
    assert_eq!(release["ok"], true);
    let get = sdk_call(
        &sdk,
        "lab_get_device",
        json!({"device_id":"bench-probe-01"}),
    )
    .await;
    assert_eq!(get["data"]["leased"], false);
    let reverse = sdk_call(&sdk, "lab_acquire", acquire("bench-probe-01")).await;
    assert_eq!(reverse["ok"], true);
    let conflict = fixture
        .http("alice", "lab_acquire", acquire("bench-uart-01"))
        .await;
    assert_error(&conflict, "BUSY");
    assert_eq!(fixture.dispatches("lab_acquire"), 5);
    sdk.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn simultaneous_http_and_sdk_acquire_has_one_winner_and_one_busy_without_replay() {
    let fixture = Fixture::start().await;
    let sdk = fixture.sdk("bob").await;
    // Both independent network operations wait at the same start barrier. The
    // third participant releases them only after both futures are ready.
    let start = tokio::sync::Barrier::new(3);
    let http = async {
        start.wait().await;
        fixture
            .http("alice", "lab_acquire", acquire("bench-uart-01"))
            .await
    };
    let mcp = async {
        start.wait().await;
        sdk_call(&sdk, "lab_acquire", acquire("bench-probe-01")).await
    };
    let (http, mcp, _) = tokio::join!(http, mcp, start.wait());
    assert_eq!(
        [&http, &mcp]
            .iter()
            .filter(|value| value["ok"] == true)
            .count(),
        1
    );
    let (winner, loser, owner) = if http["ok"] == true {
        (&http, &mcp, "alice")
    } else {
        (&mcp, &http, "bob")
    };
    assert_error(loser, "BUSY");
    // Unavailable/unknown responses fail the assertions above, never trigger a
    // retry. Each explicit acquire reaches the fixture handler exactly once.
    assert_eq!(fixture.dispatches("lab_acquire"), 2);
    let view = fixture
        .http(
            "alice",
            "lab_get_device",
            json!({"device_id":"bench-uart-01"}),
        )
        .await;
    assert_eq!(view["data"]["leased"], true);
    let independent = sdk_call(&sdk, "lab_acquire", acquire("bench-usb-01")).await;
    assert_eq!(independent["ok"], true);
    assert_eq!(fixture.dispatches("lab_acquire"), 3);
    let release = fixture
        .http(
            owner,
            "lab_release",
            json!({"lease_id":winner["data"]["lease_id"]}),
        )
        .await;
    assert_eq!(release["ok"], true);
    sdk.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn foreign_leases_and_observer_writes_are_denied_by_shared_core() {
    let fixture = Fixture::start().await;
    let alice = fixture.sdk("alice").await;
    let bob = fixture.sdk("bob").await;
    let observer = fixture.sdk("observer").await;
    let grant = sdk_call(&alice, "lab_acquire", acquire("bench-uart-01")).await;
    let lease = grant["data"]["lease_id"].clone();
    for operation in ["lab_renew", "lab_release"] {
        let args = if operation == "lab_renew" {
            json!({"lease_id":lease,"ttl_seconds":30})
        } else {
            json!({"lease_id":lease})
        };
        let http = fixture.http("bob", operation, args.clone()).await;
        let mcp = sdk_call(&bob, operation, args).await;
        assert_error(&http, "FORBIDDEN");
        assert_eq!(http["error"], mcp["error"]);
    }
    assert_error(
        &sdk_call(&observer, "lab_acquire", acquire("bench-usb-01")).await,
        "FORBIDDEN",
    );
    assert_error(
        &fixture
            .http("observer", "lab_acquire", acquire("bench-usb-01"))
            .await,
        "FORBIDDEN",
    );
    alice.cancel().await.unwrap();
    bob.cancel().await.unwrap();
    observer.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn strict_arguments_and_limits_match_across_transports() {
    let fixture = Fixture::start().await;
    let sdk = fixture.sdk("alice").await;
    let tools = sdk.list_tools(None).await.unwrap();
    assert_eq!(tools.tools.len(), 7);
    assert!(
        tools
            .tools
            .iter()
            .all(|tool| tool.input_schema.get("additionalProperties") == Some(&json!(false)))
    );
    for (operation, args) in [
        (
            "lab_acquire",
            json!({"device_id":"bench-uart-01","owner":"bob"}),
        ),
        (
            "lab_acquire",
            json!({"device_id":"bench-uart-01","ttl_seconds":14}),
        ),
        (
            "lab_acquire",
            json!({"device_id":"bench-uart-01","ttl_seconds":601}),
        ),
        ("lab_list_devices", json!({"unexpected":true})),
        ("lab_release", json!({"lease_id":"fake","owner":"bob"})),
        ("job_status", json!({"job_id":"fake","owner":"bob"})),
    ] {
        let http = fixture.http("alice", operation, args.clone()).await;
        let mcp = sdk_call(&sdk, operation, args).await;
        assert_error(&http, "INVALID_ARGUMENT");
        assert_eq!(http["error"], mcp["error"]);
    }
    assert_eq!(fixture.dispatches("lab_acquire"), 0);
    sdk.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn middleware_protects_every_mcp_http_method_and_checks_headers() {
    let fixture = Fixture::start().await;
    for method in [
        Method::GET,
        Method::POST,
        Method::DELETE,
        Method::OPTIONS,
        Method::PUT,
        Method::HEAD,
        Method::PATCH,
    ] {
        let response = fixture.raw(method.clone(), "/mcp").send().await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        let response = fixture
            .raw(method, "/mcp")
            .bearer_auth("not-a-fixture-credential")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    for path in ["/mcp", "/probe/lab_acquire"] {
        for (header, value) in [("host", "evil.invalid"), ("origin", "https://evil.invalid")] {
            let response = fixture
                .raw(Method::POST, path)
                .bearer_auth(fixture.credential("alice"))
                .header(header, value)
                .json(&json!({}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
    }
    for method in [Method::GET, Method::DELETE] {
        let response = fixture
            .raw(method, "/mcp")
            .bearer_auth(fixture.credential("alice"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
    }
    assert_eq!(fixture.dispatches("lab_acquire"), 0);
    fixture.shutdown().await;
}

#[tokio::test]
async fn each_sdk_tool_and_resource_uses_current_request_identity() {
    let fixture = Fixture::start().await;
    let job = fixture.seed_job().await;
    let sdk = fixture.sdk("alice").await;
    let grant = sdk_call(&sdk, "lab_acquire", acquire("bench-uart-01")).await;
    let lease = grant["data"]["lease_id"].clone();
    // The same SDK peer and header now map to another trusted principal.
    fixture.set_identity("alice", "bob", Role::Tester);
    assert_error(
        &sdk_call(&sdk, "lab_release", json!({"lease_id":lease})).await,
        "FORBIDDEN",
    );
    fixture.set_identity("alice", "alice", Role::Observer);
    assert_error(
        &sdk_call(&sdk, "lab_acquire", acquire("bench-usb-01")).await,
        "FORBIDDEN",
    );
    let resource = sdk
        .read_resource(ReadResourceRequestParams::new("lab://devices"))
        .await
        .unwrap();
    assert!(!resource.contents.is_empty());
    fixture.set_identity("alice", "bob", Role::Tester);
    let owned = sdk
        .read_resource(ReadResourceRequestParams::new(format!(
            "lab://jobs/{}",
            job.as_str()
        )))
        .await
        .unwrap();
    assert_eq!(
        super::fixture::resource_value(owned)["data"]["job_id"],
        job.as_str()
    );
    fixture.set_identity("alice", "alice", Role::Observer);
    let foreign = sdk
        .read_resource(ReadResourceRequestParams::new(format!(
            "lab://jobs/{}",
            job.as_str()
        )))
        .await
        .unwrap();
    assert_error(&super::fixture::resource_value(foreign), "FORBIDDEN");
    fixture.set_role("alice", Role::Tester);
    let restored = sdk_call(&sdk, "lab_acquire", acquire("bench-usb-01")).await;
    assert_eq!(restored["ok"], true);
    assert_eq!(
        sdk_call(&sdk, "lab_release", json!({"lease_id":lease})).await["ok"],
        true
    );
    fixture.revoke("alice");
    assert!(sdk.list_resources(None).await.is_err());
    assert!(
        sdk.read_resource(ReadResourceRequestParams::new("lab://devices"))
            .await
            .is_err()
    );
    assert!(
        sdk.call_tool(rmcp::model::CallToolRequestParams::new("lab_list_devices"))
            .await
            .is_err()
    );
    sdk.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn job_tools_and_resources_enforce_owner_without_remote_read_endpoint() {
    let fixture = Fixture::start().await;
    let job = fixture.seed_job().await;
    let alice = fixture.sdk("alice").await;
    let bob = fixture.sdk("bob").await;
    let args = json!({"job_id":job});
    let http = fixture.http("bob", "job_status", args.clone()).await;
    let mcp = sdk_call(&bob, "job_status", args.clone()).await;
    assert_eq!(http["data"], mcp["data"]);
    assert_eq!(mcp["data"]["job_id"], job.as_str());
    assert_error(
        &sdk_call(&alice, "job_status", args.clone()).await,
        "FORBIDDEN",
    );
    assert_error(
        &sdk_call(&alice, "job_cancel", args.clone()).await,
        "FORBIDDEN",
    );
    let cancel_http = fixture.http("bob", "job_cancel", args.clone()).await;
    let cancel_mcp = sdk_call(&bob, "job_cancel", args).await;
    assert_error(&cancel_http, "INVALID_ARGUMENT");
    assert_eq!(cancel_http["ok"], cancel_mcp["ok"]);
    assert_eq!(cancel_http["error"], cancel_mcp["error"]);
    let resource = bob
        .read_resource(ReadResourceRequestParams::new(format!(
            "lab://jobs/{}",
            job.as_str()
        )))
        .await
        .unwrap();
    assert_eq!(
        super::fixture::resource_value(resource)["data"]["job_id"],
        job.as_str()
    );
    let listed = bob.list_resources(None).await.unwrap();
    assert!(
        listed
            .resources
            .iter()
            .any(|resource| resource.uri == "lab://devices")
    );
    let capabilities = bob
        .read_resource(ReadResourceRequestParams::new("lab://capabilities"))
        .await
        .unwrap();
    let capabilities = super::fixture::resource_value(capabilities);
    assert!(capabilities["data"][0]["capabilities"].is_array());
    let templates = bob.list_resource_templates(None).await.unwrap();
    assert_eq!(
        templates.resource_templates[0].uri_template,
        "lab://jobs/{job_id}"
    );
    alice.cancel().await.unwrap();
    bob.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn unavailable_response_after_acquire_does_not_replay_side_effect() {
    let fixture = Fixture::start().await;
    let sdk = fixture.sdk("alice").await;
    fixture.suppress_next_response();
    let result = sdk
        .call_tool(
            rmcp::model::CallToolRequestParams::new("lab_acquire")
                .with_arguments(acquire("bench-uart-01").as_object().unwrap().clone()),
        )
        .await;
    assert!(result.is_err());
    assert_eq!(fixture.dispatches("lab_acquire"), 1);
    let view = fixture
        .http(
            "alice",
            "lab_get_device",
            json!({"device_id":"bench-probe-01"}),
        )
        .await;
    assert_eq!(view["data"]["leased"], true);
    sdk.cancel().await.unwrap();
    fixture.shutdown().await;
}

#[tokio::test]
async fn revocation_after_middleware_rejects_cached_bound_client_before_core_operation() {
    let fixture = Fixture::start().await;
    let sdk = fixture.sdk("alice").await;
    let (reached, resume) = fixture.pause_next_tool();
    let request = sdk_call(&sdk, "lab_acquire", acquire("bench-uart-01"));
    let revoke = async {
        reached.await.unwrap();
        fixture.revoke("alice");
        resume.send(()).unwrap();
    };
    let (result, ()) = tokio::join!(request, revoke);
    assert_error(&result, "UNAUTHORIZED");
    let view = fixture
        .http(
            "bob",
            "lab_get_device",
            json!({"device_id":"bench-uart-01"}),
        )
        .await;
    assert_eq!(view["data"]["leased"], false);
    sdk.cancel().await.unwrap();
    fixture.shutdown().await;
}
