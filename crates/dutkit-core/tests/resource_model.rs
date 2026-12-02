use dutkit_core::{
    config::Config,
    resources::{DeviceCatalog, DeviceIdentity, DeviceObservation, ObservationState},
};
use dutkit_protocol::{Capability, DeviceKind, ErrorCode};

const CONFIG: &str = r#"schema_version = 1
[server]
bind = "127.0.0.1"
port = 8765
max_request_bytes = 65536
[[devices]]
id = "board-uart"
kind = "uart"
physical_resource_group = "board-a"
baudrate = 115200
permissions = ["read_logs"]
max_read_bytes = 8192
[devices.selector]
by_id = "/dev/serial/by-id/MOCK_UART"
[[devices]]
id = "board-probe"
kind = "debug_probe"
physical_resource_group = "board-a"
profile = "safe-board"
permissions = ["status"]
[devices.selector]
serial = "MOCK_PROBE"
[[devices]]
id = "independent-usb"
kind = "usb"
physical_resource_group = "board-b"
permissions = ["inventory"]
[devices.selector]
vid = 'abcd'
pid = '1234'
serial = "MOCK_USB"
"#;

fn ready(identity: &str) -> ObservationState {
    ObservationState::Ready {
        identity: DeviceIdentity::try_from(identity.to_owned()).unwrap(),
    }
}

#[test]
fn every_device_requires_an_explicit_valid_group() {
    assert!(Config::parse(CONFIG).is_ok());
    for replacement in [
        "",
        "physical_resource_group = ''\n",
        "physical_resource_group = '../board'\n",
    ] {
        let invalid = CONFIG.replace("physical_resource_group = \"board-a\"\n", replacement);
        assert!(Config::parse(&invalid).is_err());
    }
}

#[test]
fn catalog_groups_interfaces_without_inheriting_capabilities() {
    let catalog = DeviceCatalog::from_config(&Config::parse(CONFIG).unwrap());
    let group = catalog.group("board-a").unwrap();
    assert_eq!(group.id().as_str(), "board-a");
    let members: Vec<_> = group.members().iter().map(|id| id.as_str()).collect();
    assert_eq!(members, ["board-probe", "board-uart"]);
    assert_eq!(catalog.group("board-b").unwrap().members().len(), 1);
    assert_eq!(catalog.groups().count(), 2);
    assert_eq!(catalog.devices().count(), 3);
    let uart = catalog.device("board-uart").unwrap();
    assert_eq!(uart.id().as_str(), "board-uart");
    assert_eq!(uart.group_id().as_str(), "board-a");
    assert_eq!(uart.kind(), DeviceKind::Uart);
    assert_eq!(uart.capabilities(), &[Capability::ReadLogs]);
    assert_eq!(uart.configuration().kind(), DeviceKind::Uart);
    let probe = catalog.device("board-probe").unwrap();
    assert_eq!(probe.capabilities(), &[Capability::Status]);
    assert_eq!(catalog.device("missing").unwrap_err(), ErrorCode::NotFound);
    assert_eq!(catalog.group("missing").unwrap_err(), ErrorCode::NotFound);
}

#[test]
fn duplicate_interfaces_are_rejected_even_with_different_groups_or_hex_case() {
    let usb = CONFIG
        .split("[[devices]]\nid = \"independent-usb\"")
        .nth(1)
        .unwrap();
    for group in ["board-a", "board-b"] {
        let duplicate = format!(
            "{CONFIG}[[devices]]\nid = \"duplicate-usb\"{}",
            usb.replace("board-b", group).replace("'abcd'", "'ABCD'")
        );
        assert!(Config::parse(&duplicate).is_err());
    }
}

#[test]
fn catalog_order_is_deterministic_and_definitions_are_owned() {
    let catalog = DeviceCatalog::from_config(&Config::parse(CONFIG).unwrap());
    let groups: Vec<_> = catalog.groups().map(|group| group.id().as_str()).collect();
    assert_eq!(groups, ["board-a", "board-b"]);
    let devices: Vec<_> = catalog
        .devices()
        .map(|device| device.id().as_str())
        .collect();
    assert_eq!(devices, ["board-probe", "board-uart", "independent-usb"]);
    // Drop the input config: catalog owns immutable definitions, not references.
    assert_eq!(
        catalog.device("board-uart").unwrap().capabilities(),
        &[Capability::ReadLogs]
    );
}

#[test]
fn observations_are_offline_until_explicitly_observed_and_unchanged_polls_are_stable() {
    let mut observation = DeviceObservation::default();
    assert_eq!(observation.state(), &ObservationState::Offline);
    assert_eq!(observation.generation(), Some(0));
    assert_eq!(observation.update(ObservationState::Offline), Ok(false));
    assert_eq!(observation.update(ready("mock-a")), Ok(true));
    assert_eq!(observation.generation(), Some(1));
    assert_eq!(observation.update(ready("mock-a")), Ok(false));
    assert_eq!(observation.generation(), Some(1));
}

#[test]
fn unplug_replug_and_identity_changes_never_reuse_a_generation() {
    let mut observation = DeviceObservation::default();
    for (generation, state) in [
        ready("mock-a"),
        ObservationState::Offline,
        ready("mock-a"),
        ready("mock-b"),
        ObservationState::Faulted,
        ready("mock-b"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(observation.update(state.clone()), Ok(true));
        assert_eq!(observation.state(), &state);
        assert_eq!(observation.generation(), Some(generation as u64 + 1));
    }
    // Availability recovery here is NOT a cleanup/reconciliation or lease decision.
}

#[test]
fn identity_is_bounded_and_redacted_in_debug_output() {
    for value in [
        "".to_owned(),
        " ".to_owned(),
        "bad\nidentity".to_owned(),
        "x".repeat(1025),
    ] {
        assert_eq!(
            DeviceIdentity::try_from(value).unwrap_err(),
            ErrorCode::InvalidArgument
        );
    }
    let identity = DeviceIdentity::try_from("MOCK_PRIVATE_IDENTITY".to_owned()).unwrap();
    assert!(!format!("{identity:?}").contains("MOCK_PRIVATE_IDENTITY"));
    let mut observation = DeviceObservation::default();
    observation
        .update(ObservationState::Ready { identity })
        .unwrap();
    assert!(!format!("{observation:?}").contains("MOCK_PRIVATE_IDENTITY"));
}
