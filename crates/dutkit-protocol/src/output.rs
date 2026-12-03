//! Safe public projections, independent of storage and hardware internals.
use crate::{Capability, DeviceKind, ErrorCode, Id};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ApiResponse<T> {
    Success(Success<T>),
    Failure(Failure),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Success<T> {
    #[serde(deserialize_with = "true_only")]
    ok: bool,
    pub request_id: Id,
    pub data: T,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    #[serde(deserialize_with = "false_only")]
    ok: bool,
    pub request_id: Id,
    pub error: ApiError,
}

fn true_only<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    if bool::deserialize(d)? {
        Ok(true)
    } else {
        Err(serde::de::Error::custom("expected true"))
    }
}
fn false_only<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    if !bool::deserialize(d)? {
        Ok(false)
    } else {
        Err(serde::de::Error::custom("expected false"))
    }
}

impl<T> ApiResponse<T> {
    pub fn success(request_id: Id, data: T) -> Self {
        Self::Success(Success {
            ok: true,
            request_id,
            data,
        })
    }
    pub fn failure(request_id: Id, code: ErrorCode) -> Self {
        Self::Failure(Failure {
            ok: false,
            request_id,
            error: ApiError {
                code,
                message: code.to_string(),
                retryable: false,
            },
        })
    }
    pub fn error_code(&self) -> Option<ErrorCode> {
        match self {
            Self::Success(_) => None,
            Self::Failure(f) => Some(f.error.code),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(deserialize_with = "false_only")]
    pub retryable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyOutput {}

/// Untrusted binary device data, encoded as canonical padded RFC 4648 base64.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadLogsOutput {
    pub device_id: Id,
    pub lease_id: Id,
    #[serde(deserialize_with = "bounded_base64")]
    pub data_base64: String,
    pub next_cursor: Id,
    pub truncated: bool,
    #[serde(deserialize_with = "true_only")]
    pub untrusted: bool,
}

fn bounded_base64<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let text = String::deserialize(d)?;
    let bytes = text.as_bytes();
    let value = |b| match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let padding = bytes.iter().rev().take_while(|b| **b == b'=').count();
    let content = bytes.len().saturating_sub(padding);
    let valid = bytes.len() <= 10924
        && bytes.len() % 4 == 0
        && padding <= 2
        && bytes.len() / 4 * 3 - padding <= 8192
        && bytes[..content].iter().all(|b| value(*b).is_some())
        && match padding {
            1 => content > 0 && value(bytes[content - 1]).is_some_and(|v| v & 3 == 0),
            2 => content > 0 && value(bytes[content - 1]).is_some_and(|v| v & 15 == 0),
            _ => true,
        };
    if valid {
        Ok(text)
    } else {
        Err(serde::de::Error::custom("invalid bounded canonical base64"))
    }
}

impl std::fmt::Debug for ReadLogsOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UntrustedReadLogsOutput")
            .field("device_id", &self.device_id)
            .field("encoded_byte_count", &self.data_base64.len())
            .field("truncated", &self.truncated)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthOutput {
    pub version: String,
    pub uptime_ms: u64,
    pub backend: String,
    pub devices: usize,
    pub ready_adapters: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceAvailability {
    Offline,
    Ready,
    Faulted,
}

/// No other backend may be asserted by this mock-only software slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebugBackend {
    Mock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DebugServiceState {
    NotConfigured,
    Unknown,
    Stopped,
    Running,
}

/// Probe presence and service state are independent. Running is explicit mock
/// fixture state, never evidence of OpenOCD, TCP readiness or target access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DebugStatusOutput {
    pub device_id: Id,
    pub probe_availability: DeviceAvailability,
    pub service_state: DebugServiceState,
    pub backend: DebugBackend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceOutput {
    pub device_id: Id,
    pub kind: DeviceKind,
    pub capabilities: Vec<Capability>,
    pub availability: DeviceAvailability,
    pub leased: bool,
    pub executing: bool,
    pub reconciliation_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseOutput {
    pub lease_id: Id,
    /// Logical configured group and members; never selectors or hardware IDs.
    pub group_id: Id,
    pub members: Vec<Id>,
    /// Remaining monotonic lifetime at projection time, never an absolute clock.
    pub expires_in_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandInterfaceOutput {
    pub device_id: Id,
    pub kind: DeviceKind,
    pub capabilities: Vec<Capability>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandStatus {
    Available,
    Busy,
    Offline,
    RecoveryRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandOutput {
    pub stand_id: Id,
    pub state: StandStatus,
    pub interfaces: Vec<StandInterfaceOutput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandLeaseStatus {
    Active,
    Revoking,
    RecoveryRequired,
    Released,
    Expired,
    Revoked,
    Restarted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandLeaseOutput {
    pub lease_id: Id,
    pub stand_id: Id,
    pub state: StandLeaseStatus,
    pub expires_in_ms: u64,
    pub interfaces: Vec<StandInterfaceOutput>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentStandLeaseOutput {
    #[serde(deserialize_with = "Option::deserialize")]
    pub lease: Option<StandLeaseOutput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Running,
    Succeeded,
    Failed,
    Canceled,
    OutcomeUnknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobOutput {
    pub job_id: Id,
    pub owner: Id,
    pub device_id: Id,
    pub state: JobStatus,
}
