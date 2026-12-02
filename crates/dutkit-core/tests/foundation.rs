use dutkit_core::{
    clock::{Clock, ManualClock},
    config::Config,
    policy::{Action, Role, authorize},
};
use dutkit_protocol::{Capability, DeviceKind, ErrorCode};
use std::time::Duration;

const CONFIG: &str = r#"schema_version = 1
[server]
bind = "127.0.0.1"
port = 8765
max_request_bytes = 65536
[[devices]]
id = "uart-1"
kind = "uart"
physical_resource_group = "board-1"
baudrate = 115200
permissions = ["read_logs"]
max_read_bytes = 8192
[devices.selector]
by_id = "/dev/serial/by-id/APPROVED_EXAMPLE"
"#;

#[test]
fn main_configuration_accepts_only_toml() {
    let toml = r#"schema_version = 1
devices = []
[server]
bind = "127.0.0.1"
port = 8765
max_request_bytes = 65536
"#;
    assert!(Config::parse(toml).is_ok());
}

#[test]
fn legacy_yaml_configuration_is_rejected() {
    let yaml = "schema_version: 1\nserver:\n  bind: 127.0.0.1\n  port: 8765\n  max_request_bytes: 65536\ndevices: []\n";
    assert!(Config::parse(yaml).is_err());
}

#[test]
fn configuration_is_strict_at_each_level() {
    assert!(Config::parse(CONFIG).is_ok());
    for config in [
        CONFIG.replace("schema_version = 1", "schema_version = 2"),
        format!("unknown = true\n{CONFIG}"),
        CONFIG.replace("port =", "secret = 'value'\nport ="),
        CONFIG.replace("baudrate =", "unknown = true\nbaudrate ="),
        CONFIG.replace("by_id =", "unknown = true\nby_id ="),
        CONFIG.replace("127.0.0.1", "0.0.0.0"),
        CONFIG.replace("port = 8765", "port = 0"),
        CONFIG.replace("max_request_bytes = 65536", "max_request_bytes = 0"),
        CONFIG.replace("max_read_bytes = 8192", "max_read_bytes = 8193"),
        CONFIG.replace("baudrate = 115200", "baudrate = 0"),
        CONFIG.replace("read_logs", "status"),
        CONFIG.replace("\"read_logs\"", "\"read_logs\", \"read_logs\""),
        CONFIG.replace("uart-1", "../uart"),
        CONFIG.replace("/dev/serial/by-id/APPROVED_EXAMPLE", "relative"),
    ] {
        assert!(Config::parse(&config).is_err(), "{config}");
    }
}

#[test]
fn duplicate_ids_and_selectors_are_rejected() {
    let device = format!("[[devices]]{}", CONFIG.split("[[devices]]").nth(1).unwrap());
    assert!(Config::parse(&format!("{CONFIG}{device}")).is_err());
    assert!(Config::parse(&format!("{CONFIG}{}", device.replace("uart-1", "uart-2"))).is_err());
}

#[test]
fn config_lookup_does_not_accept_unknown_ids() {
    let config = Config::parse(CONFIG).unwrap();
    assert!(config.device("uart-1").is_ok());
    assert_eq!(config.device("unknown").unwrap_err(), ErrorCode::NotFound);
}

#[test]
fn parser_errors_do_not_echo_sensitive_input() {
    for input in [
        CONFIG.replace("115200", "SECRET_LOCAL_PATH"),
        CONFIG.replace("115200", "'SECRET_LOCAL_PATH'"),
        CONFIG.replace("/dev/serial/by-id/APPROVED_EXAMPLE", "SECRET_LOCAL_PATH"),
        format!("SECRET_LOCAL_PATH = true\n{CONFIG}"),
    ] {
        let error = Config::parse(&input).unwrap_err();
        for rendered in [error.to_string(), format!("{error:?}")] {
            assert!(!rendered.contains("SECRET_LOCAL_PATH"));
            assert!(!rendered.contains("/dev/"));
        }
    }
}

#[test]
fn policy_intersects_role_kind_and_configured_capabilities() {
    let caps = [Capability::ReadLogs, Capability::ApprovedTestExchange];
    for role in [Role::Observer, Role::Tester, Role::Operator] {
        assert_eq!(
            authorize(role, Action::Inventory, DeviceKind::Uart, &[]),
            Ok(())
        );
    }
    assert_eq!(
        authorize(Role::Observer, Action::Acquire, DeviceKind::Uart, &caps),
        Err(ErrorCode::Forbidden)
    );
    assert_eq!(
        authorize(Role::Observer, Action::ReadLogs, DeviceKind::Uart, &caps),
        Err(ErrorCode::Forbidden)
    );
    assert_eq!(
        authorize(Role::Tester, Action::ReadLogs, DeviceKind::Uart, &caps),
        Ok(())
    );
    assert_eq!(
        authorize(Role::Tester, Action::ReadLogs, DeviceKind::Uart, &[]),
        Err(ErrorCode::Forbidden)
    );
    assert_eq!(
        authorize(Role::Tester, Action::ReadLogs, DeviceKind::Usb, &caps),
        Err(ErrorCode::Forbidden)
    );
    // Operator is not an implicit remote tester or an authorization bypass.
    assert_eq!(
        authorize(Role::Operator, Action::ReadLogs, DeviceKind::Uart, &caps),
        Err(ErrorCode::Forbidden)
    );
}

#[test]
fn manual_clock_advances_without_sleep_and_detects_overflow() {
    let mut clock = ManualClock::default();
    assert_eq!(clock.elapsed(), Duration::ZERO);
    clock.advance(Duration::from_secs(60)).unwrap();
    assert_eq!(clock.elapsed(), Duration::from_secs(60));
    assert!(clock.advance(Duration::MAX).is_err());
    assert_eq!(clock.elapsed(), Duration::from_secs(60));
}

#[test]
fn example_config_validates_all_kinds_without_opening_devices() {
    let config = Config::parse(include_str!("../../../config/lab.example.toml")).unwrap();
    assert_eq!(config.devices().len(), 3);
    assert!(config.server().bind.is_loopback());
    assert_eq!(config.server().port, 8765);
    assert_eq!(config.server().max_request_bytes, 65536);
    assert_eq!(
        config.device("bench-probe-01").unwrap().kind(),
        DeviceKind::DebugProbe
    );
    assert_eq!(
        config.device("bench-usb-01").unwrap().permissions(),
        &[Capability::Inventory]
    );
}

#[test]
fn debug_and_usb_selectors_are_strict_unambiguous_and_unique() {
    let example = include_str!("../../../config/lab.example.toml");
    for config in [
        example.replace("vid = '1234'", "vid = 'xyz1'"),
        example.replace("pid = '5678'", "pid = '12345'"),
        example.replace("serial = \"REPLACE_WITH_APPROVED_SERIAL\"", "serial = ''"),
        example.replace(
            "serial = \"REPLACE_WITH_APPROVED_SERIAL\"",
            "serial = \"bad\\nserial\"",
        ),
        example.replace(
            "permissions = [\"status\"]",
            "permissions = [\"read_logs\"]",
        ),
        example.replace(
            "permissions = [\"inventory\"]",
            "permissions = [\"status\"]",
        ),
        example.replace(
            "serial = \"REPLACE_WITH_APPROVED_SERIAL\"",
            "unknown = true\nserial = \"REPLACE_WITH_APPROVED_SERIAL\"",
        ),
        example.replace("profile = \"approved-test-board\"", "profile = \"../path\""),
    ] {
        assert!(Config::parse(&config).is_err(), "{config}");
    }
    let usb = example
        .split("[[devices]]\nid = \"bench-usb-01\"")
        .nth(1)
        .unwrap();
    assert!(Config::parse(&format!("{example}[[devices]]\nid = \"another-usb\"{usb}")).is_err());
    let debug = example
        .split("[[devices]]\nid = \"bench-probe-01\"")
        .nth(1)
        .unwrap()
        .split("[[devices]]\nid = \"bench-usb-01\"")
        .next()
        .unwrap();
    assert!(
        Config::parse(&format!(
            "{example}[[devices]]\nid = \"another-probe\"{debug}"
        ))
        .is_err()
    );
}

#[test]
fn invalid_documents_and_noncanonical_paths_fail_closed() {
    for config in [
        String::new(),
        "[".to_owned(),
        "x".repeat(1_048_577),
        format!("{CONFIG}---\n{CONFIG}"),
        CONFIG.replace("port = 8765", "port = 8765\nport = 8766"),
        CONFIG.replace("kind = \"uart\"", "kind = \"unknown\""),
        CONFIG.replace("schema_version = 1\n", ""),
        CONFIG.replace("schema_version = 1", "schema_version = '1'"),
        CONFIG.replace("schema_version = 1", "schema_version = 1.0"),
        CONFIG.replace("schema_version = 1", "schema_version = -1"),
        CONFIG.replace("schema_version = 1", "schema_version = 4294967296"),
        CONFIG.replace("port = 8765", "port = 65536"),
        CONFIG.replace(
            "max_request_bytes = 65536",
            "max_request_bytes = 4294967296",
        ),
        CONFIG.replace("max_read_bytes = 8192", "max_read_bytes = 0"),
        CONFIG.replace("by_id =", "by_id = 'duplicate'\nby_id ="),
        CONFIG.replace(
            "permissions = [\"read_logs\"]",
            "permissions = [\"unknown\"]",
        ),
    ] {
        assert!(Config::parse(&config).is_err());
    }
    for tail in ["", ".", "..", "./alias", "../alias", "a/b", "/alias"] {
        let config = CONFIG.replace("APPROVED_EXAMPLE", tail);
        assert!(Config::parse(&config).is_err(), "{tail}");
    }
    assert!(Config::parse(&CONFIG.replace("127.0.0.1", "::1")).is_ok());
    assert!(
        Config::parse(&CONFIG.replace("permissions = [\"read_logs\"]", "permissions = []")).is_ok()
    );
}

#[test]
fn complete_role_action_kind_capability_matrix() {
    let caps = [
        Capability::ReadLogs,
        Capability::ApprovedTestExchange,
        Capability::Status,
        Capability::Inventory,
    ];
    for role in [Role::Observer, Role::Tester, Role::Operator] {
        for kind in [DeviceKind::Uart, DeviceKind::DebugProbe, DeviceKind::Usb] {
            for action in [
                Action::Inventory,
                Action::Acquire,
                Action::ReadLogs,
                Action::TestExchange,
                Action::DebugStatus,
            ] {
                let allowed = match action {
                    Action::Inventory => true,
                    Action::Acquire => role == Role::Tester,
                    Action::ReadLogs | Action::TestExchange => {
                        role == Role::Tester && kind == DeviceKind::Uart
                    }
                    Action::DebugStatus => kind == DeviceKind::DebugProbe,
                };
                assert_eq!(
                    authorize(role, action, kind, &caps).is_ok(),
                    allowed,
                    "{role:?} {action:?} {kind:?}"
                );
                assert_eq!(
                    authorize(role, action, kind, &[]).is_ok(),
                    action == Action::Inventory
                );
            }
        }
    }
}

#[test]
fn production_clock_is_monotonic() {
    let clock = dutkit_core::clock::MonotonicClock::default();
    let before = clock.elapsed();
    assert!(clock.elapsed() >= before);
}
