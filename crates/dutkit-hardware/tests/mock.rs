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

#[test]
fn local_stop_confirmation_inspects_fault_and_identity_without_io() {
    let mut adapter = MockAdapter::new("identity-a", vec![1]);
    assert_eq!(adapter.confirm_stopped("identity-a"), Ok(()));
    for fault in [
        MockFault::Offline,
        MockFault::Timeout,
        MockFault::OutcomeUnknown,
    ] {
        adapter.set_fault(Some(fault));
        assert_eq!(
            adapter.confirm_stopped("identity-a"),
            Err(ErrorCode::OutcomeUnknown)
        );
        // A safe return from a faulted read does not implicitly clear the fault.
        assert!(adapter.read("identity-a", 1).is_err());
        let attempts = adapter.attempts();
        assert_eq!(
            adapter.confirm_stopped("identity-a"),
            Err(ErrorCode::OutcomeUnknown)
        );
        assert_eq!(adapter.attempts(), attempts);
    }
    adapter.set_fault(None);
    assert_eq!(
        adapter.confirm_stopped("identity-b"),
        Err(ErrorCode::IdentityChanged)
    );
    assert_eq!(adapter.confirm_stopped("identity-a"), Ok(()));
    assert_eq!(adapter.attempts(), 3);
}
