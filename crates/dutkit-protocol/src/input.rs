use crate::ErrorCode;
use serde::{Deserialize, Serialize};

/// Opaque registry/protocol identifier, never a filesystem path or credential.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Id(String);

impl Id {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Id {
    type Error = ErrorCode;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty()
            || value.len() > 128
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(ErrorCode::InvalidArgument);
        }
        Ok(Self(value))
    }
}

impl From<Id> for String {
    fn from(value: Id) -> Self {
        value.0
    }
}

macro_rules! bounded {
    ($name:ident, $min:literal, $max:literal, $default:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
        #[serde(try_from = "u64", into = "u64")]
        pub struct $name(u64);

        impl $name {
            pub fn get(self) -> u64 {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self($default)
            }
        }

        impl TryFrom<u64> for $name {
            type Error = ErrorCode;
            fn try_from(value: u64) -> Result<Self, Self::Error> {
                if ($min..=$max).contains(&value) {
                    Ok(Self(value))
                } else {
                    Err(ErrorCode::InvalidArgument)
                }
            }
        }

        impl From<$name> for u64 {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

bounded!(TtlSeconds, 15, 600, 60);
bounded!(ReadLimit, 1, 8192, 4096);
bounded!(ExchangeTimeout, 100, 5000, 1000);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TestExchangeRequest {
    pub device_id: Id,
    pub lease_id: Id,
    pub test_profile_id: Id,
    #[serde(default)]
    pub timeout_ms: ExchangeTimeout,
    pub idempotency_key: Id,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AcquireRequest {
    pub device_id: Id,
    #[serde(default)]
    pub ttl_seconds: TtlSeconds,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReadLogsRequest {
    pub device_id: Id,
    pub lease_id: Id,
    pub cursor: Option<Id>,
    #[serde(default)]
    pub limit_bytes: ReadLimit,
}
