use dutkit_protocol::{Capability, DeviceKind, ErrorCode, Id};
use serde::Deserialize;
use std::{collections::HashSet, fmt, net::IpAddr};

/// Parsed and validated config. Consumers cannot mutate it past validation.
#[derive(Debug)]
pub struct Config(RawConfig);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigError;

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid configuration: check schema, fields, selectors and limits")
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    schema_version: u32,
    server: ServerConfig,
    devices: Vec<DeviceConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerConfig {
    pub bind: IpAddr,
    pub port: u16,
    pub max_request_bytes: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DeviceConfig {
    Uart {
        id: Id,
        physical_resource_group: Id,
        selector: UartSelector,
        baudrate: u32,
        permissions: Vec<Capability>,
        max_read_bytes: u16,
    },
    DebugProbe {
        id: Id,
        physical_resource_group: Id,
        selector: SerialSelector,
        profile: Id,
        permissions: Vec<Capability>,
    },
    Usb {
        id: Id,
        physical_resource_group: Id,
        selector: UsbSelector,
        permissions: Vec<Capability>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UartSelector {
    pub by_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SerialSelector {
    pub serial: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsbSelector {
    pub vid: String,
    pub pid: String,
    pub serial: String,
}

impl Config {
    /// Read-only parsing; does not open devices, sockets, or a runtime DB.
    pub fn parse(yaml: &str) -> Result<Self, ConfigError> {
        // Bound parser input as well as future HTTP requests.
        if yaml.len() > 1_048_576 {
            return Err(ConfigError);
        }
        let raw: RawConfig = serde_yaml_ng::from_str(yaml).map_err(|_| ConfigError)?;
        if raw.schema_version != 1
            || !raw.server.bind.is_loopback()
            || raw.server.port == 0
            || raw.server.max_request_bytes == 0
        {
            return Err(ConfigError);
        }
        let mut ids = HashSet::new();
        let mut selectors = HashSet::new();
        for device in &raw.devices {
            if !ids.insert(device.id()) || !selectors.insert(device.selector_key()) {
                return Err(ConfigError);
            }
            device.validate()?;
        }
        Ok(Self(raw))
    }

    pub fn server(&self) -> &ServerConfig {
        &self.0.server
    }

    pub fn devices(&self) -> &[DeviceConfig] {
        &self.0.devices
    }

    pub fn device(&self, id: &str) -> Result<&DeviceConfig, ErrorCode> {
        self.devices()
            .iter()
            .find(|device| device.id().as_str() == id)
            .ok_or(ErrorCode::NotFound)
    }
}

impl DeviceConfig {
    pub fn group_id(&self) -> &Id {
        match self {
            Self::Uart {
                physical_resource_group,
                ..
            }
            | Self::DebugProbe {
                physical_resource_group,
                ..
            }
            | Self::Usb {
                physical_resource_group,
                ..
            } => physical_resource_group,
        }
    }

    pub fn id(&self) -> &Id {
        match self {
            Self::Uart { id, .. } | Self::DebugProbe { id, .. } | Self::Usb { id, .. } => id,
        }
    }

    pub fn kind(&self) -> DeviceKind {
        match self {
            Self::Uart { .. } => DeviceKind::Uart,
            Self::DebugProbe { .. } => DeviceKind::DebugProbe,
            Self::Usb { .. } => DeviceKind::Usb,
        }
    }

    pub fn permissions(&self) -> &[Capability] {
        match self {
            Self::Uart { permissions, .. }
            | Self::DebugProbe { permissions, .. }
            | Self::Usb { permissions, .. } => permissions,
        }
    }

    fn selector_key(&self) -> (DeviceKind, String, String, String) {
        match self {
            Self::Uart { selector, .. } => (
                self.kind(),
                selector.by_id.clone(),
                String::new(),
                String::new(),
            ),
            Self::DebugProbe { selector, .. } => (
                self.kind(),
                selector.serial.clone(),
                String::new(),
                String::new(),
            ),
            Self::Usb { selector, .. } => (
                self.kind(),
                selector.vid.to_ascii_lowercase(),
                selector.pid.to_ascii_lowercase(),
                selector.serial.clone(),
            ),
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let mut unique = HashSet::new();
        if self
            .permissions()
            .iter()
            .any(|c| !c.supports(self.kind()) || !unique.insert(c))
        {
            return Err(ConfigError);
        }
        let valid = match self {
            Self::Uart {
                selector,
                baudrate,
                max_read_bytes,
                ..
            } => {
                selector
                    .by_id
                    .strip_prefix("/dev/serial/by-id/")
                    .is_some_and(|name| {
                        !name.is_empty()
                            && name != "."
                            && name != ".."
                            && !name.contains('/')
                            && !name.chars().any(char::is_control)
                    })
                    && *baudrate > 0
                    && (1..=8192).contains(max_read_bytes)
            }
            Self::DebugProbe { selector, .. } => valid_serial(&selector.serial),
            Self::Usb { selector, .. } => {
                let hex = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_hexdigit());
                hex(&selector.vid) && hex(&selector.pid) && valid_serial(&selector.serial)
            }
        };
        if valid { Ok(()) } else { Err(ConfigError) }
    }
}

fn valid_serial(serial: &str) -> bool {
    !serial.trim().is_empty() && serial.len() <= 256 && !serial.chars().any(char::is_control)
}
