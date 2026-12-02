use dutkit_protocol::TestExchangeRequest;
use serde_json::json;

#[test]
fn exchange_requires_key_and_bounded_fixed_profile_metadata_only() {
    let input = json!({"device_id":"uart","lease_id":"lease","test_profile_id":"mock-loopback-v1","timeout_ms":100,"idempotency_key":"key"});
    let request: TestExchangeRequest = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(request.timeout_ms.get(), 100);
    for field in ["owner", "bytes", "command", "path"] {
        let mut bad = input.clone();
        bad[field] = json!("forbidden");
        assert!(serde_json::from_value::<TestExchangeRequest>(bad).is_err());
    }
    for timeout in [0, 99, 5001] {
        let mut bad = input.clone();
        bad["timeout_ms"] = json!(timeout);
        assert!(serde_json::from_value::<TestExchangeRequest>(bad).is_err());
    }
    let mut bad = input;
    bad.as_object_mut().unwrap().remove("idempotency_key");
    assert!(serde_json::from_value::<TestExchangeRequest>(bad).is_err());
}
