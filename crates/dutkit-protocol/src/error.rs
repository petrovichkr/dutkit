use serde::{Deserialize, Serialize};
use std::fmt;

/// Safe domain errors. Adapter diagnostics and raw payloads are never embedded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    Unauthorized,
    Forbidden,
    NotFound,
    Busy,
    LeaseExpired,
    DeviceOffline,
    IdentityChanged,
    Timeout,
    RateLimited,
    ApprovalRequired,
    InvalidArgument,
    OutcomeUnknown,
}

impl ErrorCode {
    /// No generic error authorizes automatic operation replay.
    pub fn retryable(self) -> bool {
        false
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Unauthorized => "authentication required",
            Self::Forbidden => "operation forbidden",
            Self::NotFound => "resource not found",
            Self::Busy => "resource busy",
            Self::LeaseExpired => "lease expired",
            Self::DeviceOffline => "device offline",
            Self::IdentityChanged => "device identity changed",
            Self::Timeout => "operation timed out",
            Self::RateLimited => "rate limit exceeded",
            Self::ApprovalRequired => "operator approval required",
            Self::InvalidArgument => "invalid argument",
            Self::OutcomeUnknown => "operation outcome unknown",
        };
        f.write_str(message)
    }
}

impl std::error::Error for ErrorCode {}
