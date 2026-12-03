//! Shared transport-independent types. No device or storage access.

mod error;
mod input;
mod output;

pub use output::*;

pub use error::ErrorCode;
pub use input::{
    AcquireRequest, ExchangeTimeout, Id, ReadLimit, ReadLogsRequest, TestExchangeRequest,
    TtlSeconds,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Uart,
    DebugProbe,
    Usb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ReadLogs,
    ApprovedTestExchange,
    UartStream,
    Status,
    Inventory,
}

impl Capability {
    pub fn supports(self, kind: DeviceKind) -> bool {
        matches!(
            (self, kind),
            (
                Self::ReadLogs | Self::ApprovedTestExchange | Self::UartStream,
                DeviceKind::Uart
            ) | (Self::Status, DeviceKind::DebugProbe)
                | (Self::Inventory, DeviceKind::Usb)
        )
    }
}
