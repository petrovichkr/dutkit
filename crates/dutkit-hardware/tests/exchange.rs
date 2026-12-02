use dutkit_hardware::{MockAdapter, MockFault};
use dutkit_protocol::ErrorCode;

#[test]
fn fixed_mock_loopback_is_independent_of_fixture_reads_and_rejects_unapproved_metadata() {
    let mut adapter = MockAdapter::new("identity", vec![255, 0, 1]);
    assert_eq!(
        adapter.fixed_loopback_exchange("identity", "other", 100),
        Err(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        adapter.fixed_loopback_exchange("identity", "mock-loopback-v1", 99),
        Err(ErrorCode::InvalidArgument)
    );
    assert_eq!(adapter.exchange_attempts(), 0);
    adapter
        .fixed_loopback_exchange("identity", "mock-loopback-v1", 100)
        .unwrap();
    assert_eq!(adapter.exchange_attempts(), 1);
    assert_eq!(adapter.attempts(), 0);
    for (fault, error) in [
        (MockFault::Timeout, ErrorCode::Timeout),
        (MockFault::OutcomeUnknown, ErrorCode::OutcomeUnknown),
        (MockFault::Offline, ErrorCode::DeviceOffline),
    ] {
        adapter.set_fault(Some(fault));
        assert_eq!(
            adapter.fixed_loopback_exchange("identity", "mock-loopback-v1", 5000),
            Err(error)
        );
    }
    adapter.set_fault(None);
    assert_eq!(
        adapter.fixed_loopback_exchange("foreign", "mock-loopback-v1", 100),
        Err(ErrorCode::IdentityChanged)
    );
    assert_eq!(adapter.exchange_attempts(), 5);
    assert_eq!(adapter.attempts(), 0);
}
