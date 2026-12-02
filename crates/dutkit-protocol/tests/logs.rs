use dutkit_protocol::ReadLogsOutput;
use serde_json::json;

#[test]
fn logs_output_is_strict_bounded_canonical_binary_and_debug_redacted() {
    let output = json!({"device_id":"uart","lease_id":"lease","data_base64":"AP/igqw=","next_cursor":"cursor","truncated":false,"untrusted":true});
    let data: ReadLogsOutput = serde_json::from_value(output.clone()).unwrap();
    assert!(!format!("{data:?}").contains("AP/igqw="));
    for encoded in ["A", "====", "Zg", "Zh==", "Zm9=", "AA=A", "AA\n=", "éé"] {
        let mut bad = output.clone();
        bad["data_base64"] = json!(encoded);
        assert!(
            serde_json::from_value::<ReadLogsOutput>(bad).is_err(),
            "{encoded}"
        );
    }
    let mut bad = output.clone();
    bad["data_base64"] = json!("A".repeat(10924)); // 8193 decoded bytes.
    assert!(serde_json::from_value::<ReadLogsOutput>(bad).is_err());
    let mut bad = output.clone();
    bad["untrusted"] = json!(false);
    assert!(serde_json::from_value::<ReadLogsOutput>(bad).is_err());
    let mut bad = output;
    bad["owner"] = json!("alice");
    assert!(serde_json::from_value::<ReadLogsOutput>(bad).is_err());
}
