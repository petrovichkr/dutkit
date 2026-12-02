use dutkit_hardware::inventory::{
    DeviceKind, InventoryError, MAX_PATH_BYTES, MAX_RECORDS, MAX_SERIAL_BYTES, Match, Snapshot,
    SnapshotRecord, UsbSelector,
};

fn selector() -> UsbSelector {
    UsbSelector::new(DeviceKind::UsbUart, "0403", "6011").unwrap()
}

fn record(path: &str, port: u16) -> SnapshotRecord {
    SnapshotRecord::new(
        path,
        selector()
            .with_serial("synthetic-secret-serial")
            .unwrap()
            .with_interface(0)
            .with_port_number(port)
            .with_id_path("synthetic-private-topology")
            .unwrap(),
    )
    .unwrap()
}

fn identity(snapshot: &Snapshot, selector: &UsbSelector) -> String {
    match snapshot.match_selector(selector).unwrap() {
        Match::Unique(handle) => handle.identity_source().as_local_str().to_owned(),
        Match::Offline => panic!("expected a unique match"),
    }
}

#[test]
fn shared_serial_is_ambiguous_never_first_match() {
    let selected = selector().with_serial("synthetic-secret-serial").unwrap();
    for records in [
        vec![record("/synthetic/a", 0), record("/synthetic/b", 1)],
        vec![record("/synthetic/b", 1), record("/synthetic/a", 0)],
    ] {
        let snapshot = Snapshot::new(records).unwrap();
        assert_eq!(
            snapshot.match_selector(&selected).unwrap_err(),
            InventoryError::Ambiguous
        );
    }
}

#[test]
fn multiport_requires_explicit_port_even_with_interface_and_topology() {
    let snapshot =
        Snapshot::new(vec![record("/synthetic/a", 0), record("/synthetic/b", 1)]).unwrap();
    let selected = selector()
        .with_serial("synthetic-secret-serial")
        .unwrap()
        .with_interface(0)
        .with_id_path("synthetic-private-topology")
        .unwrap();
    assert_eq!(
        snapshot.match_selector(&selected).unwrap_err(),
        InventoryError::Ambiguous
    );
    let selected = selected.with_port_number(1);
    let Match::Unique(handle) = snapshot.match_selector(&selected).unwrap() else {
        panic!("unique");
    };
    assert_eq!(handle.record_index(), 1);
    let reversed =
        Snapshot::new(vec![record("/synthetic/b", 1), record("/synthetic/a", 0)]).unwrap();
    assert_eq!(
        identity(&snapshot, &selected),
        identity(&reversed, &selected)
    );
}

#[test]
fn unplug_replug_and_changed_identity_are_explicit_snapshots() {
    let before = Snapshot::new(vec![record("/synthetic/a", 0)]).unwrap();
    let offline = Snapshot::new(vec![]).unwrap();
    assert!(matches!(
        offline.match_selector(&selector()).unwrap(),
        Match::Offline
    ));
    let replug = Snapshot::new(vec![record("/synthetic/a", 0)]).unwrap();
    assert_eq!(
        identity(&before, &selector()),
        identity(&replug, &selector())
    );
    let replaced = Snapshot::new(vec![
        SnapshotRecord::new(
            "/synthetic/a",
            selector()
                .with_serial("replacement")
                .unwrap()
                .with_interface(0)
                .with_port_number(0)
                .with_id_path("synthetic-private-topology")
                .unwrap(),
        )
        .unwrap(),
    ])
    .unwrap();
    assert_ne!(
        identity(&before, &selector()),
        identity(&replaced, &selector())
    );
    assert!(matches!(
        replaced
            .match_selector(&selector().with_serial("synthetic-secret-serial").unwrap())
            .unwrap(),
        Match::Offline
    ));
}

#[test]
fn duplicate_identity_paths_are_rejected_regardless_of_order_or_details() {
    for records in [
        vec![record("/synthetic/a", 0), record("/synthetic/a", 1)],
        vec![record("/synthetic/a", 1), record("/synthetic/a", 0)],
    ] {
        assert_eq!(
            Snapshot::new(records).unwrap_err(),
            InventoryError::DuplicateIdentity
        );
    }
}

#[test]
fn every_explicit_field_must_match_no_missing_detail_inheritance() {
    let snapshot = Snapshot::new(vec![record("/synthetic/a", 0)]).unwrap();
    for selected in [
        UsbSelector::new(DeviceKind::UsbUart, "ffff", "6011").unwrap(),
        UsbSelector::new(DeviceKind::UsbUart, "0403", "ffff").unwrap(),
        selector().with_serial("other").unwrap(),
        selector().with_interface(1),
        selector().with_port_number(1),
        selector().with_id_path("other").unwrap(),
        UsbSelector::new(DeviceKind::UsbDebug, "0403", "6011").unwrap(),
    ] {
        assert!(matches!(
            snapshot.match_selector(&selected).unwrap(),
            Match::Offline
        ));
    }
    let missing = Snapshot::new(vec![
        SnapshotRecord::new("/synthetic/a", selector()).unwrap(),
    ])
    .unwrap();
    for selected in [
        selector().with_serial("any").unwrap(),
        selector().with_interface(0),
        selector().with_port_number(0),
        selector().with_id_path("any").unwrap(),
    ] {
        assert!(matches!(
            missing.match_selector(&selected).unwrap(),
            Match::Offline
        ));
    }
}

#[test]
fn usb_and_debug_variants_are_exact_not_activation_or_service_status() {
    for kind in [DeviceKind::Usb, DeviceKind::UsbDebug] {
        let selected = UsbSelector::new(kind, "ABCD", "00ef").unwrap();
        let snapshot = Snapshot::new(vec![
            SnapshotRecord::new("/synthetic/probe", selected).unwrap(),
        ])
        .unwrap();
        assert!(matches!(
            snapshot
                .match_selector(&UsbSelector::new(kind, "abcd", "00EF").unwrap())
                .unwrap(),
            Match::Unique(_)
        ));
    }
}

#[test]
fn malformed_vid_pid_are_rejected_without_echoing_input() {
    for value in [
        "",
        "123",
        "12345",
        "0x12",
        "zzzz",
        " 123",
        "１２３４",
        "123\n",
    ] {
        for result in [
            UsbSelector::new(DeviceKind::Usb, value, "0000"),
            UsbSelector::new(DeviceKind::Usb, "0000", value),
        ] {
            assert_eq!(result.unwrap_err(), InventoryError::InvalidUsbId);
        }
    }
}

#[test]
fn serial_topology_path_and_snapshot_limits_are_bounded() {
    let largest = selector()
        .with_serial(&"s".repeat(MAX_SERIAL_BYTES))
        .unwrap()
        .with_id_path(&"p".repeat(MAX_PATH_BYTES))
        .unwrap()
        .with_interface(u8::MAX)
        .with_port_number(u16::MAX);
    let largest = Snapshot::new(vec![
        SnapshotRecord::new(&format!("/{}", "p".repeat(MAX_PATH_BYTES - 1)), largest).unwrap(),
    ])
    .unwrap();
    assert!(identity(&largest, &selector()).len() < 2048);
    assert!(
        selector()
            .with_serial(&"s".repeat(MAX_SERIAL_BYTES))
            .is_ok()
    );
    assert_eq!(
        selector()
            .with_serial(&"s".repeat(MAX_SERIAL_BYTES + 1))
            .unwrap_err(),
        InventoryError::InvalidSerial
    );
    for invalid in ["", " leading", "trailing ", "line\nbreak", "nul\0"] {
        assert_eq!(
            selector().with_serial(invalid).unwrap_err(),
            InventoryError::InvalidSerial
        );
        assert_eq!(
            selector().with_id_path(invalid).unwrap_err(),
            InventoryError::InvalidPath
        );
    }
    assert_eq!(
        selector()
            .with_id_path(&"p".repeat(MAX_PATH_BYTES + 1))
            .unwrap_err(),
        InventoryError::InvalidPath
    );
    for invalid in [
        "relative",
        "/",
        "/synthetic/../a",
        "/synthetic/./a",
        "/synthetic//a",
        "/synthetic/a/",
        "/synthetic/\n",
    ] {
        assert_eq!(
            SnapshotRecord::new(invalid, selector()).unwrap_err(),
            InventoryError::InvalidPath
        );
    }
    let at_limit = (0..MAX_RECORDS)
        .map(|i| record(&format!("/synthetic/{i}"), 0))
        .collect();
    assert!(Snapshot::new(at_limit).is_ok());
    assert_eq!(
        Snapshot::new(vec![record("/synthetic/a", 0); MAX_RECORDS + 1]).unwrap_err(),
        InventoryError::SnapshotTooLarge
    );
}

#[test]
fn debug_and_errors_never_expose_local_identifiers() {
    let selected = selector().with_serial("synthetic-secret-serial").unwrap();
    let record = record("/synthetic/private-endpoint", 0);
    let snapshot = Snapshot::new(vec![record.clone()]).unwrap();
    let matched = snapshot.match_selector(&selected).unwrap();
    let Match::Unique(handle) = &matched else {
        panic!("unique");
    };
    let diagnostic = format!(
        "{selected:?} {record:?} {snapshot:?} {matched:?} {handle:?} {:?} {}",
        handle.identity_source(),
        InventoryError::DuplicateIdentity
    );
    for private in [
        "synthetic-secret-serial",
        "/synthetic/private-endpoint",
        "synthetic-private-topology",
    ] {
        assert!(!diagnostic.contains(private));
    }
}

#[test]
fn canonical_identity_includes_all_observed_fields_without_ambiguous_encoding() {
    let base = selector()
        .with_serial("serial")
        .unwrap()
        .with_interface(0)
        .with_port_number(0)
        .with_id_path("topology")
        .unwrap();
    let baseline = Snapshot::new(vec![
        SnapshotRecord::new("/synthetic/a", base.clone()).unwrap(),
    ])
    .unwrap();
    for fields in [
        selector(),
        base.clone().with_serial("different").unwrap(),
        base.clone().with_interface(1),
        base.clone().with_port_number(1),
        base.clone().with_id_path("different").unwrap(),
    ] {
        let changed =
            Snapshot::new(vec![SnapshotRecord::new("/synthetic/a", fields).unwrap()]).unwrap();
        assert_ne!(
            identity(&baseline, &selector()),
            identity(&changed, &selector())
        );
    }
    let moved = Snapshot::new(vec![SnapshotRecord::new("/synthetic/b", base).unwrap()]).unwrap();
    assert_ne!(
        identity(&baseline, &selector()),
        identity(&moved, &selector())
    );
    let left = selector()
        .with_serial("a:1:b")
        .unwrap()
        .with_id_path("c")
        .unwrap();
    let right = selector()
        .with_serial("a")
        .unwrap()
        .with_id_path("b:1:c")
        .unwrap();
    let left = Snapshot::new(vec![SnapshotRecord::new("/synthetic/a", left).unwrap()]).unwrap();
    let right = Snapshot::new(vec![SnapshotRecord::new("/synthetic/a", right).unwrap()]).unwrap();
    assert_ne!(identity(&left, &selector()), identity(&right, &selector()));
    for fields in [
        UsbSelector::new(DeviceKind::UsbUart, "ffff", "6011").unwrap(),
        UsbSelector::new(DeviceKind::UsbUart, "0403", "ffff").unwrap(),
        UsbSelector::new(DeviceKind::UsbDebug, "0403", "6011").unwrap(),
    ] {
        let changed = Snapshot::new(vec![
            SnapshotRecord::new("/synthetic/a", fields.clone()).unwrap(),
        ])
        .unwrap();
        assert_ne!(
            identity(&baseline, &selector()),
            identity(&changed, &fields)
        );
    }
}
