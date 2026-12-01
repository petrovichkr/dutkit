use dutkit_protocol::{AcquireRequest, ErrorCode, ReadLogsRequest};

#[test]
fn acquire_defaults_and_ttl_bounds() {
    let request: AcquireRequest = serde_json::from_str(r#"{"device_id":"uart-1"}"#).unwrap();
    assert_eq!(request.ttl_seconds.get(), 60);
    for ttl in [15, 600] {
        assert!(
            serde_json::from_str::<AcquireRequest>(&format!(
                r#"{{"device_id":"uart-1","ttl_seconds":{ttl}}}"#
            ))
            .is_ok()
        );
    }
    for ttl in [0, 14, 601, u64::MAX] {
        assert!(
            serde_json::from_str::<AcquireRequest>(&format!(
                r#"{{"device_id":"uart-1","ttl_seconds":{ttl}}}"#
            ))
            .is_err()
        );
    }
}

#[test]
fn rejects_unknown_fields_and_invalid_identifiers() {
    for json in [
        r#"{"device_id":"uart-1","owner":"admin"}"#,
        r#"{"device_id":"uart-1","client_id":"admin"}"#,
        r#"{"device_id":"/dev/ttyUSB0"}"#,
        r#"{"device_id":""}"#,
        r#"{"device_id":"../uart"}"#,
    ] {
        assert!(
            serde_json::from_str::<AcquireRequest>(json).is_err(),
            "{json}"
        );
    }
}

#[test]
fn log_read_is_bounded_and_strict() {
    for limit in [1, 8192] {
        let json =
            format!(r#"{{"device_id":"uart-1","lease_id":"lease-1","limit_bytes":{limit}}}"#);
        assert!(serde_json::from_str::<ReadLogsRequest>(&json).is_ok());
    }
    for extra in [
        r#""limit_bytes":0"#,
        r#""limit_bytes":8193"#,
        r#""owner":"admin""#,
    ] {
        let json = format!(r#"{{"device_id":"uart-1","lease_id":"lease-1",{extra}}}"#);
        assert!(serde_json::from_str::<ReadLogsRequest>(&json).is_err());
    }
}

#[test]
fn errors_have_stable_codes_and_do_not_encourage_side_effect_retries() {
    assert_eq!(
        serde_json::to_string(&ErrorCode::OutcomeUnknown).unwrap(),
        "\"OUTCOME_UNKNOWN\""
    );
    for code in [
        ErrorCode::OutcomeUnknown,
        ErrorCode::Timeout,
        ErrorCode::IdentityChanged,
    ] {
        assert!(!code.retryable());
        assert!(!code.to_string().contains('/'));
    }
}

#[test]
fn identifiers_and_numeric_types_validate_at_deserialization() {
    use dutkit_protocol::Id;
    assert!(Id::try_from("a".repeat(128)).is_ok());
    for id in ["a".repeat(129), "a b".into(), "a\nb".into(), "ü".into()] {
        assert!(Id::try_from(id).is_err());
    }
    for value in ["-1", "1.5", "null", "\"60\""] {
        let json = format!(r#"{{"device_id":"uart-1","ttl_seconds":{value}}}"#);
        assert!(serde_json::from_str::<AcquireRequest>(&json).is_err());
    }
    let request: ReadLogsRequest =
        serde_json::from_str(r#"{"device_id":"uart-1","lease_id":"lease-1"}"#).unwrap();
    assert_eq!(request.limit_bytes.get(), 4096);
    let encoded = serde_json::to_string(&request).unwrap();
    assert_eq!(
        serde_json::from_str::<ReadLogsRequest>(&encoded).unwrap(),
        request
    );
    let acquire: AcquireRequest = serde_json::from_str(r#"{"device_id":"uart-1"}"#).unwrap();
    assert_eq!(
        serde_json::from_str::<AcquireRequest>(&serde_json::to_string(&acquire).unwrap()).unwrap(),
        acquire
    );
}

#[test]
fn every_domain_error_roundtrips_with_a_safe_message() {
    for code in [
        ErrorCode::Unauthorized,
        ErrorCode::Forbidden,
        ErrorCode::NotFound,
        ErrorCode::Busy,
        ErrorCode::LeaseExpired,
        ErrorCode::DeviceOffline,
        ErrorCode::IdentityChanged,
        ErrorCode::Timeout,
        ErrorCode::RateLimited,
        ErrorCode::ApprovalRequired,
        ErrorCode::InvalidArgument,
        ErrorCode::OutcomeUnknown,
    ] {
        let encoded = serde_json::to_string(&code).unwrap();
        assert_eq!(serde_json::from_str::<ErrorCode>(&encoded).unwrap(), code);
        assert!(!code.retryable());
        assert!(!code.to_string().is_empty());
    }
}
