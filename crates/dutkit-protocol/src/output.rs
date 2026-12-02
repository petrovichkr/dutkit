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
