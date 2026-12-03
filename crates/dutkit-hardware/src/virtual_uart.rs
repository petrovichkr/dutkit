//! Per-session in-memory UART. No files, detached I/O, or shared payload state.

use dutkit_protocol::ErrorCode;

pub const MAX_FRAME_BYTES: usize = 4096;
const READY: &[u8] = b"mock-uart-ready\r\n";

/// The serialized adapter owner holds this endpoint until confirmed close.
/// A fixed independent greeting provides RX evidence; subsequent bytes are
/// echoed by the simulator directly, without a queue or cross-session state.
pub struct VirtualUart {
    ready_pending: bool,
}

impl VirtualUart {
    pub(super) fn new() -> Self {
        Self {
            ready_pending: true,
        }
    }

    pub fn read_ready(&mut self) -> Option<&'static [u8]> {
        std::mem::take(&mut self.ready_pending).then_some(READY)
    }

    pub fn loopback(&mut self, input: &[u8]) -> Result<Vec<u8>, ErrorCode> {
        if input.len() > MAX_FRAME_BYTES {
            return Err(ErrorCode::InvalidArgument);
        }
        Ok(input.to_vec())
    }

    /// Consume the only endpoint. Since operations are synchronous, no write
    /// can remain pending or outlive this confirmation.
    pub fn close(self) {}
}
