use dutkit_core::storage::{JobRecord, JournalError};
use dutkit_protocol::{ErrorCode, Id, ReadLimit};
use std::{collections::BTreeMap, fmt};

/// Internal fixed mock-fixture request, not the public UART cursor/log contract.
#[derive(Debug, Clone)]
pub struct FixtureReadRequest {
    pub device_id: Id,
    pub lease_id: Id,
    pub limit: ReadLimit,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FixtureRead {
    pub job: JobRecord,
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

impl FixtureRead {
    pub fn is_untrusted(&self) -> bool {
        true
    }
}

impl fmt::Debug for FixtureRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UntrustedFixtureRead")
            .field("job", &self.job)
            .field("byte_count", &self.bytes.len())
            .field("truncated", &self.truncated)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerError {
    Core(JournalError),
    Closed,
    /// An admitted command lost its worker/reply; never automatically replay it.
    OutcomeUnknown,
    ReadFailed {
        job_id: Id,
        code: ErrorCode,
    },
}

impl From<JournalError> for WorkerError {
    fn from(error: JournalError) -> Self {
        Self::Core(error)
    }
}

impl fmt::Display for WorkerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Core(error) => error.fmt(f),
            Self::Closed => f.write_str("worker closed; command was not admitted"),
            Self::OutcomeUnknown => {
                f.write_str("worker outcome unknown; do not replay the command")
            }
            Self::ReadFailed { code, .. } => code.fmt(f),
        }
    }
}
impl std::error::Error for WorkerError {}

/// Explicit local startup fixture. Never inferred from /dev selectors or client
/// input. There is no real hardware backend in this worker.
pub struct MockDevice {
    pub(super) device_id: Id,
    pub(super) identity: String,
    pub(super) fixture: Vec<u8>,
    pub(super) test_profiles: Vec<Id>,
    pub(super) debug_service: Option<MockDebugService>,
    pub(super) log_source: Option<MockLogSource>,
}

/// Fixed trusted-local synthetic source. Not a wire-client capability, device
/// path, command, or arbitrary payload/profile parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub enum MockLogSource {
    #[serde(rename = "mock-uart-ticks-v1")]
    MockUartTicksV1,
}

/// Explicit trusted-local synthetic service state, not an OS service probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MockDebugService {
    pub running: bool,
}

impl MockDevice {
    pub fn new(device_id: Id, identity: String, fixture: Vec<u8>) -> Self {
        Self {
            device_id,
            identity,
            fixture,
            test_profiles: Vec::new(),
            debug_service: None,
            log_source: None,
        }
    }

    pub fn with_debug_service(mut self, service: Option<MockDebugService>) -> Self {
        self.debug_service = service;
        self
    }

    pub fn with_log_source(mut self, source: Option<MockLogSource>) -> Self {
        self.log_source = source;
        self
    }

    /// Explicit trusted-local opt-in, validated before opening SQLite.
    pub fn with_test_profiles(mut self, profiles: Vec<Id>) -> Self {
        self.test_profiles = profiles;
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct WorkerReport {
    pub processed_commands: u64,
    pub read_attempts: BTreeMap<String, u64>,
    pub exchange_attempts: BTreeMap<String, u64>,
}
