use dutkit_core::{config::Config, resources::DeviceCatalog};
use dutkit_protocol::{Capability, ErrorCode, Id};

const DEVICES: &str = r#"
[server]
bind = "127.0.0.1"
port = 8765
max_request_bytes = 65536

[[devices]]
id = "uart-main"
kind = "uart"
physical_resource_group = "group-a"
baudrate = 115200
permissions = ["uart_stream", "read_logs"]
max_read_bytes = 8192
[devices.selector]
by_id = "/dev/serial/by-id/MOCK_MAIN"

[[devices]]
id = "probe"
kind = "debug_probe"
physical_resource_group = "group-a"
profile = "safe-profile"
permissions = ["status"]
[devices.selector]
serial = "MOCK_PROBE"

[[devices]]
id = "uart-logs"
kind = "uart"
physical_resource_group = "group-b"
baudrate = 115200
permissions = ["read_logs"]
max_read_bytes = 8192
[devices.selector]
by_id = "/dev/serial/by-id/MOCK_LOGS"

[[devices]]
id = "usb"
kind = "usb"
physical_resource_group = "group-c"
permissions = ["inventory"]
[devices.selector]
vid = "abcd"
pid = "1234"
serial = "MOCK_USB"
"#;

const STANDS: &str = r#"
[[stands]]
id = "secondary"
physical_resource_groups = ["group-c"]

[[stands]]
id = "main"
physical_resource_groups = ["group-b", "group-a"]
uart_stream_principals = ["alice", "bob"]
"#;

fn v2() -> String {
    format!("schema_version = 2\n{DEVICES}{STANDS}")
}

#[test]
fn v2_catalog_maps_all_interfaces_of_complete_groups_to_their_stand() {
    let config = Config::parse(&v2()).unwrap();
    assert_eq!(config.schema_version(), 2);
    let catalog = DeviceCatalog::from_config(&config);
    let stand_ids: Vec<_> = catalog.stands().map(|stand| stand.id().as_str()).collect();
    assert_eq!(stand_ids, ["main", "secondary"]);

    let main = catalog.stand("main").unwrap();
    let groups: Vec<_> = main.group_ids().iter().map(Id::as_str).collect();
    let members: Vec<_> = main.members().iter().map(Id::as_str).collect();
    assert_eq!(groups, ["group-a", "group-b"]);
    assert_eq!(members, ["probe", "uart-logs", "uart-main"]);
    assert_eq!(
        catalog.stand("secondary").unwrap().members()[0].as_str(),
        "usb"
    );
    for member in members {
        assert_eq!(catalog.stand_for_device(member).unwrap().id(), main.id());
    }
    for group in groups {
        assert_eq!(catalog.stand_for_group(group).unwrap().id(), main.id());
    }
    assert_eq!(
        catalog.stand_for_device("usb").unwrap().id().as_str(),
        "secondary"
    );
    assert_eq!(catalog.stand("missing").unwrap_err(), ErrorCode::NotFound);
    assert_eq!(
        catalog.stand_for_device("missing").unwrap_err(),
        ErrorCode::NotFound
    );
    assert_eq!(
        catalog.stand_for_group("missing").unwrap_err(),
        ErrorCode::NotFound
    );
}

#[test]
fn v2_requires_explicit_uart_stream_capability_and_principal_in_own_stand() {
    let alice = Id::try_from("alice".to_owned()).unwrap();
    let outsider = Id::try_from("outsider".to_owned()).unwrap();
    let catalog = DeviceCatalog::from_config(&Config::parse(&v2()).unwrap());

    assert!(catalog.uart_stream_configured("main", "uart-main", &alice));
    for (stand, device, principal) in [
        ("main", "uart-main", &outsider),
        ("main", "uart-logs", &alice),
        ("secondary", "uart-main", &alice),
        ("main", "missing", &alice),
    ] {
        assert!(!catalog.uart_stream_configured(stand, device, principal));
    }
    assert_eq!(
        catalog.device("uart-logs").unwrap().capabilities(),
        [Capability::ReadLogs]
    );

    let config =
        Config::parse(&v2().replace("uart_stream_principals = [\"alice\", \"bob\"]", "")).unwrap();
    let catalog = DeviceCatalog::from_config(&config);
    assert!(
        catalog
            .stand("main")
            .unwrap()
            .uart_stream_principals()
            .is_empty()
    );
    assert!(!catalog.uart_stream_configured("main", "uart-main", &alice));
}

#[test]
fn v2_rejects_invalid_or_ambiguous_stand_layouts() {
    let valid = v2();
    for (label, input) in [
        ("missing stands", format!("schema_version = 2\n{DEVICES}")),
        (
            "empty catalog",
            "schema_version = 2\nstands = []\ndevices = []\n[server]\n\
             bind = '127.0.0.1'\nport = 8765\nmax_request_bytes = 65536\n"
                .to_owned(),
        ),
        ("empty stand", valid.replace("[\"group-c\"]", "[]")),
        (
            "unknown group",
            valid.replace("[\"group-c\"]", "[\"unknown\"]"),
        ),
        ("unassigned group", valid.replace("\"group-b\", ", "")),
        (
            "duplicate group in a stand",
            valid.replace("[\"group-c\"]", "[\"group-c\", \"group-c\"]"),
        ),
        (
            "shared group across stands",
            valid.replace("[\"group-c\"]", "[\"group-c\", \"group-a\"]"),
        ),
        (
            "duplicate stand id",
            valid.replace("\"secondary\"", "\"main\""),
        ),
        (
            "bad stand id",
            valid.replace("\"secondary\"", "\"../secondary\""),
        ),
        (
            "duplicate device id",
            valid.replace("\"uart-logs\"", "\"uart-main\""),
        ),
        (
            "duplicate selector",
            valid.replace("MOCK_LOGS", "MOCK_MAIN"),
        ),
        (
            "unknown stand field",
            valid.replace("[[stands]]", "[[stands]]\nowner = 'alice'"),
        ),
        (
            "unknown top-level field",
            format!("owner = 'alice'\n{valid}"),
        ),
        ("bad principal id", valid.replace("\"bob\"", "\"../bob\"")),
        ("duplicate principal", valid.replace("\"bob\"", "\"alice\"")),
        (
            "wrong device kind",
            valid.replace("\"status\"", "\"uart_stream\""),
        ),
        (
            "unknown capability",
            valid.replace("\"read_logs\"", "\"stream\""),
        ),
        (
            "unknown schema version",
            valid.replace("version = 2", "version = 3"),
        ),
    ] {
        assert!(Config::parse(&input).is_err(), "{label}");
    }
}

#[test]
fn v1_keeps_group_catalog_and_rejects_v2_fields_and_capability() {
    let legacy_devices = DEVICES.replace("\"uart_stream\", ", "");
    let valid = format!("schema_version = 1\n{legacy_devices}");
    let config = Config::parse(&valid).unwrap();
    assert_eq!(config.schema_version(), 1);
    assert!(config.stands().is_empty());
    let catalog = DeviceCatalog::from_config(&config);
    assert_eq!(catalog.stands().count(), 0);
    assert_eq!(catalog.groups().count(), 3);
    assert_eq!(
        catalog.stand_for_device("uart-main").unwrap_err(),
        ErrorCode::NotFound
    );
    for input in [
        format!("{valid}{STANDS}"),
        format!("stands = []\n{valid}"),
        format!("schema_version = 1\n{DEVICES}"),
    ] {
        assert!(Config::parse(&input).is_err());
    }
}
