use dutkit_protocol::{DebugStatusOutput, Id};
use serde_json::json;

#[test]
fn debug_status_projection_is_strict_and_never_accepts_real_backend_claims() {
    let valid = json!({"device_id":"probe","probe_availability":"ready","service_state":"unknown","backend":"mock"});
    let status: DebugStatusOutput = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(status.device_id, Id::try_from("probe".to_owned()).unwrap());
    assert_eq!(serde_json::to_value(status).unwrap(), valid);
    for (field, value) in [
        ("backend", json!("openocd")),
        ("service_state", json!("healthy")),
        ("probe_availability", json!("connected")),
        ("host", json!("localhost")),
        ("port", json!(3333)),
        ("pid", json!(123)),
        ("path", json!("/dev/private")),
    ] {
        let mut invalid = valid.clone();
        invalid[field] = value;
        assert!(serde_json::from_value::<DebugStatusOutput>(invalid).is_err());
    }
    for field in [
        "device_id",
        "backend",
        "probe_availability",
        "service_state",
    ] {
        let mut invalid = valid.clone();
        invalid.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<DebugStatusOutput>(invalid).is_err());
    }
}
