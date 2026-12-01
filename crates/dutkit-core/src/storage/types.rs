use dutkit_protocol::{ErrorCode, Id};
use std::fmt;

/// No database diagnostics, local paths or adapter output escape through errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalError {
    Domain(ErrorCode),
    Unavailable,
    AlreadyOwned,
    IncompatibleDatabase,
    RegistryChanged,
    SequenceExhausted,
    ClockInvalid,
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Domain(code) => code.fmt(f),
            Self::Unavailable => f.write_str(
                "safety journal unavailable; do not dispatch or retry hardware operations",
            ),
            Self::AlreadyOwned => f.write_str("runtime database already owned"),
            Self::IncompatibleDatabase => {
                f.write_str("database is foreign or has an unsupported schema")
            }
            Self::RegistryChanged => {
                f.write_str("persisted resource topology differs; explicit migration required")
            }
            Self::SequenceExhausted => f.write_str("journal sequence exhausted"),
            Self::ClockInvalid => f.write_str("monotonic clock invalid; runtime must stop"),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<rusqlite::Error> for JournalError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Unavailable
    }
}

impl From<ErrorCode> for JournalError {
    fn from(code: ErrorCode) -> Self {
        Self::Domain(code)
    }
}

macro_rules! stored_enum {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),+ }

        impl $name {
            pub(super) fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $value),+ }
            }

            pub(super) fn parse(value: &str) -> rusqlite::Result<Self> {
                match value {
                    $($value => Ok(Self::$variant)),+,
                    _ => Err(rusqlite::Error::InvalidQuery),
                }
            }
        }
    };
}

stored_enum!(JobState {
    Queued => "queued", Running => "running", Succeeded => "succeeded",
    Failed => "failed", Canceled => "canceled", OutcomeUnknown => "outcome_unknown",
});

stored_enum!(BlockReason {
    RestartedOperation => "restarted_operation",
    UncertainResult => "uncertain_result",
    CleanupFailed => "cleanup_failed",
    ObservationChanged => "observation_changed",
});

stored_enum!(AuditAction {
    Queued => "queued", Started => "started", Finished => "finished",
    Canceled => "canceled", Recovered => "recovered",
    ObservationChanged => "observation_changed",
});

/// Trusted adapter outcome, not deserializable remote input. "Safe" requires
/// actual confirmation that no operation/cleanup remains active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    SafeSuccess,
    SafeFailure,
    Uncertain,
    CleanupFailed,
}

/// Metadata supplied by authenticated orchestration, never by job/tool arguments.
/// This storage context does not grant a role, a lease or permission to do I/O.
pub struct JournalContext {
    pub(super) principal_id: Id,
    pub(super) request_id: Id,
}

impl JournalContext {
    pub fn new(principal_id: Id, request_id: Id) -> Self {
        Self {
            principal_id,
            request_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRecord {
    pub id: Id,
    pub epoch: u64,
    pub owner_id: Id,
    pub device_id: Id,
    pub group_id: Id,
    pub state: JobState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRecord {
    pub revision: u64,
    pub group_id: Id,
    pub job_id: Id,
    pub reason: BlockReason,
}

/// UTC Unix milliseconds and measured bookkeeping duration, not adapter payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditEvent {
    pub epoch: u64,
    pub timestamp_unix_ms: u64,
    pub duration_ms: u64,
    pub principal_id: Option<Id>,
    pub request_id: Option<Id>,
    pub device_id: Id,
    pub group_id: Id,
    pub job_id: Id,
    pub action: AuditAction,
    pub result: JobState,
}
