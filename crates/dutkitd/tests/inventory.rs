use dutkit_core::{config::Config, resources::DeviceCatalog};
use dutkit_hardware::inventory::{DeviceKind, Snapshot, SnapshotRecord, UsbSelector};
use dutkitd::inventory::{CatalogMatch, match_catalog};

fn catalog() -> DeviceCatalog {
    let config = Config::parse(
        r#"
schema_version = 1
[server]
bind = "127.0.0.1"
port = 8090
max_request_bytes = 4096
[[devices]]
kind = "uart"
id = "console"
physical_resource_group = "board"
baudrate = 115200
max_read_bytes = 1024
permissions = ["read_logs"]
[devices.selector]
by_id = "/dev/serial/by-id/private-port-1"
[[devices]]
kind = "debug_probe"
id = "probe"
physical_resource_group = "board"
profile = "debug"
permissions = ["status"]
[devices.selector]
serial = "private-serial"
[[devices]]
kind = "usb"
id = "usb"
physical_resource_group = "board"
permissions = ["inventory"]
[devices.selector]
vid = "ABCD"
pid = "1234"
serial = "private-serial"
"#,
    )
    .unwrap();
    DeviceCatalog::from_config(&config)
}

fn record(kind: DeviceKind, path: &str, vid: &str, serial: &str, port: u16) -> SnapshotRecord {
    SnapshotRecord::new(
        path,
        UsbSelector::new(kind, vid, "1234")
            .unwrap()
            .with_serial(serial)
            .unwrap()
            .with_port_number(port),
    )
    .unwrap()
}

#[test]
fn empty_snapshot_is_offline_for_exactly_the_approved_catalog() {
    let catalog = catalog();
    let snapshot = Snapshot::new(vec![]).unwrap();
    let matched = match_catalog(&catalog, &snapshot);
    assert_eq!(matched.iter().count(), 3);
    for (id, state) in matched.iter() {
        assert!(catalog.device(id).is_ok());
        assert!(matches!(state, CatalogMatch::Offline));
    }
    assert!(matched.get("unapproved").is_none());
}

#[test]
fn debug_serial_scans_all_vids_and_fails_closed_in_both_orders() {
    for reverse in [false, true] {
        let mut records = vec![
            record(
                DeviceKind::UsbDebug,
                "/private/probe-a",
                "0001",
                "private-serial",
                0,
            ),
            record(
                DeviceKind::UsbDebug,
                "/private/probe-b",
                "ffff",
                "private-serial",
                1,
            ),
        ];
        if reverse {
            records.reverse();
        }
        let snapshot = Snapshot::new(records).unwrap();
        assert!(matches!(
            match_catalog(&catalog(), &snapshot).get("probe"),
            Some(CatalogMatch::Ambiguous)
        ));
    }
}

#[test]
fn uart_matches_exact_caller_supplied_endpoint_not_shared_serial_or_parent() {
    let snapshot = Snapshot::new(vec![
        record(
            DeviceKind::UsbUart,
            "/dev/serial/by-id/private-port-0",
            "abcd",
            "private-serial",
            0,
        ),
        record(
            DeviceKind::UsbUart,
            "/dev/serial/by-id/private-port-1",
            "abcd",
            "private-serial",
            1,
        ),
    ])
    .unwrap();
    let catalog = catalog();
    let matched = match_catalog(&catalog, &snapshot);
    let Some(CatalogMatch::Unique(endpoint)) = matched.get("console") else {
        panic!("expected one matched UART endpoint")
    };
    assert_eq!(endpoint.handle().record_index(), 1);
    assert!(matches!(matched.get("usb"), Some(CatalogMatch::Offline)));
    assert!(matches!(matched.get("probe"), Some(CatalogMatch::Offline)));
}

#[test]
fn usb_requires_exact_kind_vid_pid_serial_and_rejects_multiple_ports() {
    let snapshot = Snapshot::new(vec![
        record(
            DeviceKind::Usb,
            "/private/usb-a",
            "abcd",
            "private-serial",
            0,
        ),
        record(
            DeviceKind::Usb,
            "/private/usb-b",
            "ABCD",
            "private-serial",
            1,
        ),
    ])
    .unwrap();
    assert!(matches!(
        match_catalog(&catalog(), &snapshot).get("usb"),
        Some(CatalogMatch::Ambiguous)
    ));
    for (kind, vid, serial) in [
        (DeviceKind::UsbDebug, "abcd", "private-serial"),
        (DeviceKind::UsbUart, "abcd", "private-serial"),
        (DeviceKind::Usb, "ffff", "private-serial"),
        (DeviceKind::Usb, "abcd", "other-serial"),
    ] {
        let snapshot =
            Snapshot::new(vec![record(kind, "/private/not-usb", vid, serial, 0)]).unwrap();
        assert!(matches!(
            match_catalog(&catalog(), &snapshot).get("usb"),
            Some(CatalogMatch::Offline)
        ));
    }
    let wrong_pid = Snapshot::new(vec![
        SnapshotRecord::new(
            "/private/wrong-pid",
            UsbSelector::new(DeviceKind::Usb, "abcd", "5678")
                .unwrap()
                .with_serial("private-serial")
                .unwrap(),
        )
        .unwrap(),
    ])
    .unwrap();
    assert!(matches!(
        match_catalog(&catalog(), &wrong_pid).get("usb"),
        Some(CatalogMatch::Offline)
    ));
}

fn usb_identity(snapshot: &Snapshot) -> dutkit_core::resources::DeviceIdentity {
    let matched = match_catalog(&catalog(), snapshot);
    let Some(CatalogMatch::Unique(endpoint)) = matched.get("usb") else {
        panic!("expected unique USB match")
    };
    endpoint.local_comparison_identity()
}

#[test]
fn unplug_and_changed_replug_remain_distinct_without_core_mutation() {
    let first = Snapshot::new(vec![record(
        DeviceKind::Usb,
        "/private/usb",
        "abcd",
        "private-serial",
        0,
    )])
    .unwrap();
    let repeated = Snapshot::new(vec![record(
        DeviceKind::Usb,
        "/private/usb",
        "ABCD",
        "private-serial",
        0,
    )])
    .unwrap();
    let changed = Snapshot::new(vec![record(
        DeviceKind::Usb,
        "/private/usb",
        "abcd",
        "private-serial",
        1,
    )])
    .unwrap();
    assert_eq!(usb_identity(&first), usb_identity(&repeated));
    assert_ne!(usb_identity(&first), usb_identity(&changed));
    let empty = Snapshot::new(vec![]).unwrap();
    assert!(matches!(
        match_catalog(&catalog(), &empty).get("usb"),
        Some(CatalogMatch::Offline)
    ));
}

#[test]
fn unknown_observations_do_not_extend_membership_or_capabilities() {
    let catalog = catalog();
    let before: Vec<_> = catalog
        .devices()
        .map(|d| (d.id().clone(), d.capabilities().to_vec()))
        .collect();
    let snapshot = Snapshot::new(vec![record(
        DeviceKind::Usb,
        "/private/unknown",
        "ffff",
        "unknown",
        0,
    )])
    .unwrap();
    let matched = match_catalog(&catalog, &snapshot);
    assert_eq!(matched.iter().count(), before.len());
    assert!(
        matched
            .iter()
            .all(|(_, state)| matches!(state, CatalogMatch::Offline))
    );
    let after: Vec<_> = catalog
        .devices()
        .map(|d| (d.id().clone(), d.capabilities().to_vec()))
        .collect();
    assert_eq!(before, after);
    assert_eq!(catalog.group("board").unwrap().members().len(), 3);
}

#[test]
fn all_match_diagnostics_redact_local_identity_material() {
    let snapshot = Snapshot::new(vec![record(
        DeviceKind::Usb,
        "/private/sensitive-endpoint",
        "abcd",
        "private-serial",
        0,
    )])
    .unwrap();
    let matched = match_catalog(&catalog(), &snapshot);
    let debug = format!("{matched:?}");
    for secret in [
        "/private",
        "private-serial",
        "dutkit-usb-observation",
        "abcd",
    ] {
        assert!(!debug.contains(secret), "diagnostic leaked local identity");
    }
    assert!(debug.contains("Unique"));
}

#[test]
fn maximum_canonical_identity_fits_core_comparison_via_fixed_digest() {
    let path = format!("/{}", "p".repeat(511));
    let snapshot = Snapshot::new(vec![
        SnapshotRecord::new(
            &path,
            UsbSelector::new(DeviceKind::Usb, "abcd", "1234")
                .unwrap()
                .with_serial("private-serial")
                .unwrap()
                .with_id_path(&"t".repeat(512))
                .unwrap(),
        )
        .unwrap(),
    ])
    .unwrap();
    let matched = match_catalog(&catalog(), &snapshot);
    let Some(CatalogMatch::Unique(endpoint)) = matched.get("usb") else {
        panic!("expected USB match")
    };
    assert!(endpoint.handle().identity_source().as_local_str().len() > 1024);
    assert_eq!(
        endpoint.local_comparison_identity(),
        endpoint.local_comparison_identity()
    );
}
