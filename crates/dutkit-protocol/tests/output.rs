use dutkit_protocol::{ApiResponse, ErrorCode, Id, LeaseOutput};
use serde_json::json;

fn id(s: &str) -> Id {
    Id::try_from(s.to_owned()).unwrap()
}

#[test]
fn common_envelopes_are_strict_and_do_not_confuse_success_and_error() {
    let response = ApiResponse::success(
        id("req-1"),
        LeaseOutput {
            lease_id: id("lease-1"),
            group_id: id("board-1"),
            members: vec![id("uart-1"), id("probe-1")],
            expires_in_ms: 123,
        },
    );
    assert_eq!(
        serde_json::to_value(response).unwrap(),
        json!({"ok":true,"request_id":"req-1","data":{"lease_id":"lease-1","group_id":"board-1","members":["uart-1","probe-1"],"expires_in_ms":123}})
    );
    for value in [
        json!({"ok":false,"request_id":"req-1","data":{}}),
        json!({"ok":true,"request_id":"req-1","error":{"code":"BUSY","message":"resource busy","retryable":false}}),
        json!({"ok":true,"request_id":"req-1","data":{},"owner":"alice"}),
        json!({"ok":false,"request_id":"req-1","error":{"code":"BUSY","message":"resource busy","retryable":true}}),
    ] {
        assert!(serde_json::from_value::<ApiResponse<serde_json::Value>>(value).is_err());
    }
    let response: ApiResponse<LeaseOutput> = ApiResponse::failure(id("req-2"), ErrorCode::Busy);
    let value = serde_json::to_value(response).unwrap();
    assert_eq!(
        value["error"],
        json!({"code":"BUSY","message":"resource busy","retryable":false})
    );
}

#[test]
fn lease_scope_is_required_and_only_logical_identifiers_are_accepted() {
    for data in [
        json!({"lease_id":"lease-1","expires_in_ms":123}),
        json!({"lease_id":"lease-1","group_id":"board-1","members":["/dev/ttyUSB0"],"expires_in_ms":123}),
        json!({"lease_id":"lease-1","group_id":"board-1","members":["uart-1"],"expires_in_ms":123,"selector":"private"}),
    ] {
        assert!(serde_json::from_value::<LeaseOutput>(data).is_err());
    }
}
