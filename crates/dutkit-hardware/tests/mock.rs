use dutkit_hardware::{Adapter, MockAdapter, MockFault};
use dutkit_protocol::ErrorCode;

#[test]
fn mock_reads_are_bounded_binary_and_deterministic() {
    let mut adapter = MockAdapter::new("identity-a", vec![0, 255, b'\n']);
    assert_eq!(adapter.read("identity-a", 2), Ok(vec![0, 255]));
    assert_eq!(adapter.read("identity-a", 2), Ok(vec![0, 255]));
    assert_eq!(adapter.attempts(), 2);
    for limit in [0, 8193] {
        assert_eq!(
            adapter.read("identity-a", limit),
            Err(ErrorCode::InvalidArgument)
        );
    }
}

#[test]
fn mock_faults_never_retry_and_identity_is_checked() {
    let mut adapter = MockAdapter::new("identity-a", vec![1]);
    for (fault, error) in [
        (MockFault::Offline, ErrorCode::DeviceOffline),
        (MockFault::Timeout, ErrorCode::Timeout),
        (MockFault::OutcomeUnknown, ErrorCode::OutcomeUnknown),
    ] {
        adapter.set_fault(Some(fault));
        let before = adapter.attempts();
        assert_eq!(adapter.read("identity-a", 1), Err(error));
        assert_eq!(adapter.attempts(), before + 1);
    }
    adapter.set_fault(None);
    adapter.set_identity("identity-b");
    assert_eq!(
        adapter.read("identity-a", 1),
        Err(ErrorCode::IdentityChanged)
    );
    assert_eq!(adapter.read("identity-b", 1), Ok(vec![1]));
}
