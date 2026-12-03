//! Hardware adapter boundaries and deterministic simulator.

pub mod buffer;
pub mod inventory;
pub mod virtual_uart;

use dutkit_protocol::ErrorCode;

/// Internal fixture-read boundary, not a public UART ring-buffer/cursor API.
/// Only the daemon may own an adapter; policy and leases must precede calls.
pub trait Adapter {
    fn read(&mut self, expected_identity: &str, limit: u16) -> Result<Vec<u8>, ErrorCode>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockFault {
    Offline,
    Timeout,
    OutcomeUnknown,
}

pub struct MockAdapter {
    identity: String,
    fixture: Vec<u8>,
    fault: Option<MockFault>,
    attempts: u64,
    exchange_attempts: u64,
}

impl MockAdapter {
    pub fn new(identity: impl Into<String>, fixture: Vec<u8>) -> Self {
        Self {
            identity: identity.into(),
            fixture,
            fault: None,
            attempts: 0,
            exchange_attempts: 0,
        }
    }

    pub fn set_identity(&mut self, identity: impl Into<String>) {
        self.identity = identity.into();
    }

    pub fn set_fault(&mut self, fault: Option<MockFault>) {
        self.fault = fault;
    }

    pub fn attempts(&self) -> u64 {
        self.attempts
    }

    pub fn exchange_attempts(&self) -> u64 {
        self.exchange_attempts
    }

    /// Open a fresh synthetic endpoint under the serialized adapter owner.
    /// The caller must have registered and authorized the channel first.
    pub fn open_virtual_uart(
        &self,
        expected_identity: &str,
    ) -> Result<virtual_uart::VirtualUart, ErrorCode> {
        self.confirm_stopped(expected_identity)?;
        Ok(virtual_uart::VirtualUart::new())
    }

    /// Immediate synthetic transport: fixed PING is transmitted into an
    /// in-memory loopback and received/compared byte-for-byte. Never calls the
    /// fixture-read adapter, opens a port or accepts arbitrary caller payload.
    pub fn fixed_loopback_exchange(
        &mut self,
        expected_identity: &str,
        profile: &str,
        timeout_ms: u64,
    ) -> Result<(), ErrorCode> {
        if profile != "mock-loopback-v1" || !(100..=5000).contains(&timeout_ms) {
            return Err(ErrorCode::InvalidArgument);
        }
        self.exchange_attempts = self.exchange_attempts.saturating_add(1);
        if expected_identity != self.identity {
            return Err(ErrorCode::IdentityChanged);
        }
        if let Some(fault) = self.fault {
            return Err(match fault {
                MockFault::Offline => ErrorCode::DeviceOffline,
                MockFault::Timeout => ErrorCode::Timeout,
                MockFault::OutcomeUnknown => ErrorCode::OutcomeUnknown,
            });
        }
        let mut transport = std::collections::VecDeque::with_capacity(4);
        transport.extend(b"PING");
        let mut response = [0; 4];
        for byte in &mut response {
            *byte = transport.pop_front().ok_or(ErrorCode::OutcomeUnknown)?;
        }
        if response == *b"PING" && transport.is_empty() {
            Ok(())
        } else {
            Err(ErrorCode::OutcomeUnknown)
        }
    }

    /// Local observation only; do not expose physical identities through logs.
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Trusted local mock-only quiescence inspection, never a remote assertion.
    /// Every read is synchronous and this mock owns no detached work or cleanup.
    /// The serialized owner must inspect all group members in the same turn.
    /// Any injected fault (including a timeout) prevents confirmation until
    /// trusted local control explicitly clears it. Does not read or retry I/O.
    pub fn confirm_stopped(&self, expected_identity: &str) -> Result<(), ErrorCode> {
        if self.fault.is_some() {
            return Err(ErrorCode::OutcomeUnknown);
        }
        if expected_identity != self.identity {
            return Err(ErrorCode::IdentityChanged);
        }
        Ok(())
    }
}

impl Adapter for MockAdapter {
    fn read(&mut self, expected_identity: &str, limit: u16) -> Result<Vec<u8>, ErrorCode> {
        if !(1..=8192).contains(&limit) {
            return Err(ErrorCode::InvalidArgument);
        }
        self.attempts = self.attempts.saturating_add(1);
        if let Some(fault) = self.fault {
            return Err(match fault {
                MockFault::Offline => ErrorCode::DeviceOffline,
                MockFault::Timeout => ErrorCode::Timeout,
                MockFault::OutcomeUnknown => ErrorCode::OutcomeUnknown,
            });
        }
        if expected_identity != self.identity {
            return Err(ErrorCode::IdentityChanged);
        }
        Ok(self
            .fixture
            .iter()
            .take(usize::from(limit))
            .copied()
            .collect())
    }
}
