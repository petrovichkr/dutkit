use dutkit_hardware::inventory::{
    DeviceKind, InventoryError, Match, Snapshot, SnapshotRecord, UsbSelector,
};

fn record(kind: DeviceKind, path: &str, vid: &str) -> SnapshotRecord {
    SnapshotRecord::new(
        path,
        UsbSelector::new(kind, vid, "0001")
            .unwrap()
            .with_serial("shared")
            .unwrap(),
    )
    .unwrap()
}

#[test]
fn serial_only_matching_rejects_ambiguity_across_vids_and_requires_kind() {
    let snapshot = Snapshot::new(vec![
        record(DeviceKind::UsbDebug, "/private/a", "0001"),
        record(DeviceKind::UsbDebug, "/private/b", "ffff"),
    ])
    .unwrap();
    assert!(matches!(
        snapshot.match_serial(DeviceKind::UsbDebug, "shared"),
        Err(InventoryError::Ambiguous)
    ));
    assert!(matches!(
        snapshot.match_serial(DeviceKind::Usb, "shared"),
        Ok(Match::Offline)
    ));
    assert!(matches!(
        snapshot.match_serial(DeviceKind::UsbDebug, "absent"),
        Ok(Match::Offline)
    ));
}

#[test]
fn endpoint_matching_is_exact_kind_scoped_and_does_not_resolve_aliases() {
    let snapshot = Snapshot::new(vec![
        record(DeviceKind::UsbUart, "/dev/serial/by-id/port-0", "0001"),
        record(DeviceKind::UsbUart, "/dev/serial/by-id/port-1", "0001"),
    ])
    .unwrap();
    let Match::Unique(handle) = snapshot
        .match_endpoint_path(DeviceKind::UsbUart, "/dev/serial/by-id/port-1")
        .unwrap()
    else {
        panic!("expected exact endpoint")
    };
    assert_eq!(handle.record_index(), 1);
    for (kind, path) in [
        (DeviceKind::Usb, "/dev/serial/by-id/port-1"),
        (DeviceKind::UsbUart, "/dev/ttyUSB1"),
        (DeviceKind::UsbUart, "/dev/serial//by-id/port-1"),
        (DeviceKind::UsbUart, "/dev/serial/by-id/../port-1"),
    ] {
        assert!(matches!(
            snapshot.match_endpoint_path(kind, path),
            Ok(Match::Offline)
        ));
    }
}

#[test]
fn duplicate_or_noncanonical_endpoint_paths_are_rejected_before_matching() {
    assert!(matches!(
        Snapshot::new(vec![
            record(DeviceKind::Usb, "/private/a", "0001"),
            record(DeviceKind::UsbDebug, "/private/a", "ffff")
        ]),
        Err(InventoryError::DuplicateIdentity)
    ));
    for path in ["/private//a", "/private/../a", "/private/./a"] {
        assert!(matches!(
            SnapshotRecord::new(
                path,
                UsbSelector::new(DeviceKind::Usb, "0001", "0001").unwrap()
            ),
            Err(InventoryError::InvalidPath)
        ));
    }
}
