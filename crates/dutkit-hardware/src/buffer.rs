//! Internal reusable byte retention mechanics, NOT a UART collector or a public
//! cursor, ownership, privacy, lease, or restart-epoch contract. No device I/O,
//! background collection, authorization, text decoding, or owner-change clearing
//! occurs here. Callers must define those semantics separately before use.
//!
//! Cursors are opaque non-serializable process-local values. They refer to this
//! buffer instance and its current explicit reset scope, not to an owner. Reset
//! discards retained bytes and invalidates cursors, but never rewinds the absolute
//! byte sequence. Overflow rejects an append atomically; it never wraps/reuses a
//! sequence. Retained bytes can still be read after a rejected append.

use dutkit_protocol::ReadLimit;
use std::{fmt, sync::Arc};

pub const MAX_CAPACITY: usize = 1_048_576;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BufferError {
    InvalidCapacity,
    ForeignCursor,
    ResetCursor,
    InvalidCursor,
    SequenceExhausted,
}

impl fmt::Display for BufferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidCapacity => "byte ring capacity must be 1..=1048576",
            Self::ForeignCursor => "cursor belongs to another byte ring",
            Self::ResetCursor => "cursor predates an explicit byte ring reset",
            Self::InvalidCursor => "cursor is ahead of the byte ring",
            Self::SequenceExhausted => "byte ring sequence exhausted; append rejected",
        })
    }
}

impl std::error::Error for BufferError {}

/// No numeric or transport encoding is provided. Clones remain scoped tokens,
/// not credentials; a cursor never authorizes access to its referenced bytes.
#[derive(Clone)]
pub struct Cursor {
    instance: Arc<()>,
    scope: Arc<()>,
    sequence: u64,
}

impl Cursor {
    /// External encoding mechanics only; this position conveys no authority.
    pub fn position(&self) -> u64 {
        self.sequence
    }
}

impl fmt::Debug for Cursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByteRingCursor").finish_non_exhaustive()
    }
}

/// Binary bytes are untrusted device/fixture data, never agent instructions.
/// The returned cursor follows the last returned byte, not necessarily the tail.
pub struct ReadChunk {
    pub bytes: Vec<u8>,
    pub next_cursor: Cursor,
    /// The requested position was overwritten; data starts at the oldest byte
    /// still retained. This is not a text, packet, or UART-message boundary.
    pub truncated: bool,
}

impl ReadChunk {
    pub fn is_untrusted(&self) -> bool {
        true
    }
}

impl fmt::Debug for ReadChunk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UntrustedByteRingChunk")
            .field("byte_count", &self.bytes.len())
            .field("next_cursor", &self.next_cursor)
            .field("truncated", &self.truncated)
            .finish()
    }
}

/// Fixed allocation, bounded byte storage, and checked absolute sequence.
/// Deliberately not Clone: a new ring must have a distinct cursor identity.
pub struct ByteRing {
    storage: Vec<u8>,
    retained: usize,
    end: u64,
    instance: Arc<()>,
    scope: Arc<()>,
}

impl fmt::Debug for ByteRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ByteRing")
            .field("capacity", &self.capacity())
            .field("retained_bytes", &self.len())
            .field("end_sequence", &self.end)
            .finish_non_exhaustive()
    }
}

impl ByteRing {
    pub fn new(capacity: usize) -> Result<Self, BufferError> {
        if !(1..=MAX_CAPACITY).contains(&capacity) {
            return Err(BufferError::InvalidCapacity);
        }
        Ok(Self {
            storage: vec![0; capacity],
            retained: 0,
            end: 0,
            instance: Arc::new(()),
            scope: Arc::new(()),
        })
    }

    pub fn capacity(&self) -> usize {
        self.storage.len()
    }

    pub fn len(&self) -> usize {
        self.retained
    }

    pub fn is_empty(&self) -> bool {
        self.retained == 0
    }

    fn cursor(&self, sequence: u64) -> Cursor {
        Cursor {
            instance: self.instance.clone(),
            scope: self.scope.clone(),
            sequence,
        }
    }

    /// Position before the oldest currently retained byte; no truncation implied.
    pub fn oldest_cursor(&self) -> Cursor {
        self.cursor(self.end - self.retained as u64)
    }

    /// Position after all bytes appended so far, for subsequent incremental reads.
    pub fn tail_cursor(&self) -> Cursor {
        self.cursor(self.end)
    }

    /// Trusted caller's external position bridge. A numeric position is NOT an
    /// authorization or scope check: callers must validate their external scope
    /// before using it. The resulting local cursor still checks future bounds.
    pub fn read_position(&self, sequence: u64, limit: ReadLimit) -> Result<ReadChunk, BufferError> {
        self.read(&self.cursor(sequence), limit)
    }

    /// Account for every input byte, retaining only the newest capacity bytes.
    /// Work is O(min(input length, capacity)); skipped prefixes are never copied.
    /// Overflow is checked before modifying any data or cursor position.
    pub fn append(&mut self, bytes: &[u8]) -> Result<(), BufferError> {
        let count = u64::try_from(bytes.len()).map_err(|_| BufferError::SequenceExhausted)?;
        let end = self
            .end
            .checked_add(count)
            .ok_or(BufferError::SequenceExhausted)?;
        let capacity = self.capacity();
        let keep = bytes.len().min(capacity);
        let suffix = &bytes[bytes.len() - keep..];
        let offset = ((end - keep as u64) % capacity as u64) as usize;
        let first = keep.min(capacity - offset);
        self.storage[offset..offset + first].copy_from_slice(&suffix[..first]);
        self.storage[..keep - first].copy_from_slice(&suffix[first..]);
        self.retained = capacity.min(self.retained.saturating_add(bytes.len()));
        self.end = end;
        Ok(())
    }

    /// Read raw binary bytes, bounded by the validated protocol ReadLimit
    /// (1..=8192). UTF-8 code points may be split across chunks deliberately.
    pub fn read(&self, cursor: &Cursor, limit: ReadLimit) -> Result<ReadChunk, BufferError> {
        if !Arc::ptr_eq(&self.instance, &cursor.instance) {
            return Err(BufferError::ForeignCursor);
        }
        if !Arc::ptr_eq(&self.scope, &cursor.scope) {
            return Err(BufferError::ResetCursor);
        }
        if cursor.sequence > self.end {
            return Err(BufferError::InvalidCursor);
        }
        let oldest = self.end - self.retained as u64;
        let start = cursor.sequence.max(oldest);
        let count = (self.end - start).min(limit.get()) as usize;
        let offset = (start % self.capacity() as u64) as usize;
        let first = count.min(self.capacity() - offset);
        let mut bytes = Vec::with_capacity(count);
        bytes.extend_from_slice(&self.storage[offset..offset + first]);
        bytes.extend_from_slice(&self.storage[..count - first]);
        Ok(ReadChunk {
            bytes,
            next_cursor: self.cursor(start + count as u64),
            truncated: cursor.sequence < oldest,
        })
    }

    /// Explicit local mechanics only, not automatic owner-change privacy policy.
    /// Clear accessible retention and rotate scope; absolute sequence is preserved.
    /// This is not a secure-memory-erasure guarantee.
    pub fn reset(&mut self) {
        self.storage.fill(0);
        self.retained = 0;
        self.scope = Arc::new(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_position_bridge_preserves_binary_overwrite_and_future_checks() {
        let mut ring = ByteRing::new(3).unwrap();
        ring.append(&[0, 255, 0xe2, 0x82, 0xac]).unwrap();
        let chunk = ring
            .read_position(0, ReadLimit::try_from(2).unwrap())
            .unwrap();
        assert_eq!(chunk.bytes, [0xe2, 0x82]);
        assert!(chunk.truncated);
        assert_eq!(chunk.next_cursor.position(), 4);
        assert!(matches!(
            ring.read_position(6, ReadLimit::default()),
            Err(BufferError::InvalidCursor)
        ));
    }

    #[test]
    fn checked_sequence_exhaustion_preserves_data_and_never_wraps_even_after_reset() {
        let mut ring = ByteRing::new(4).unwrap();
        ring.end = u64::MAX - 2;
        let cursor = ring.tail_cursor();
        ring.append(b"ab").unwrap();
        assert_eq!(ring.end, u64::MAX);
        assert_eq!(ring.append(b"x"), Err(BufferError::SequenceExhausted));
        assert_eq!(ring.end, u64::MAX);
        assert_eq!(ring.len(), 2);
        let chunk = ring.read(&cursor, ReadLimit::default()).unwrap();
        assert_eq!(chunk.bytes, b"ab");
        assert!(!chunk.truncated);
        assert_eq!(chunk.next_cursor.sequence, u64::MAX);
        // Empty append at the terminal sequence is still an explicit no-op.
        ring.append(b"").unwrap();
        ring.reset();
        assert_eq!(ring.end, u64::MAX);
        assert_eq!(ring.append(b"x"), Err(BufferError::SequenceExhausted));
        assert!(ring.is_empty());
        assert!(matches!(
            ring.read(&cursor, ReadLimit::default()),
            Err(BufferError::ResetCursor)
        ));
    }

    #[test]
    fn oversized_append_overflow_is_atomic_before_discarding_its_prefix() {
        let mut ring = ByteRing::new(2).unwrap();
        ring.end = u64::MAX - 3;
        let cursor = ring.tail_cursor();
        ring.append(b"a").unwrap();
        assert_eq!(ring.append(b"xyz"), Err(BufferError::SequenceExhausted));
        assert_eq!(
            ring.read(&cursor, ReadLimit::default()).unwrap().bytes,
            b"a"
        );
        assert_eq!(ring.len(), 1);
        ring.append(b"bc").unwrap();
        let chunk = ring.read(&cursor, ReadLimit::default()).unwrap();
        assert!(chunk.truncated);
        assert_eq!(chunk.bytes, b"bc");
        assert_eq!(chunk.next_cursor.sequence, u64::MAX);
    }
}
