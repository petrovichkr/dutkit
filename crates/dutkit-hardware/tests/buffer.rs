use dutkit_hardware::buffer::{BufferError, ByteRing, MAX_CAPACITY};
use dutkit_protocol::ReadLimit;

fn limit(value: u64) -> ReadLimit {
    ReadLimit::try_from(value).unwrap()
}

#[test]
fn capacities_and_read_limits_are_bounded() {
    for capacity in [0, MAX_CAPACITY + 1, usize::MAX] {
        assert!(matches!(
            ByteRing::new(capacity),
            Err(BufferError::InvalidCapacity)
        ));
    }
    let mut smallest = ByteRing::new(1).unwrap();
    assert_eq!(smallest.capacity(), 1);
    smallest.append(&[0, 255]).unwrap();
    assert_eq!(smallest.len(), 1);
    assert_eq!(
        smallest
            .read(&smallest.oldest_cursor(), limit(1))
            .unwrap()
            .bytes,
        [255]
    );
    let mut largest = ByteRing::new(MAX_CAPACITY).unwrap();
    largest.append(&vec![255; MAX_CAPACITY]).unwrap();
    assert_eq!(largest.capacity(), MAX_CAPACITY);
    assert_eq!(largest.len(), MAX_CAPACITY);
    let chunk = largest.read(&largest.oldest_cursor(), limit(8192)).unwrap();
    assert_eq!(chunk.bytes.len(), 8192);
    assert!(!chunk.truncated);
    for invalid in [0, 8193, u64::MAX] {
        assert!(ReadLimit::try_from(invalid).is_err());
    }
}

#[test]
fn binary_and_split_utf8_are_bytes_not_text_messages() {
    let mut ring = ByteRing::new(16).unwrap();
    let cursor = ring.tail_cursor();
    ring.append(&[0, 255, 0xe2]).unwrap();
    ring.append(&[0x82, 0xac, b'\n']).unwrap();
    let first = ring.read(&cursor, limit(3)).unwrap();
    assert!(first.is_untrusted());
    assert_eq!(first.bytes, [0, 255, 0xe2]);
    assert!(!first.truncated);
    let second = ring.read(&first.next_cursor, limit(2)).unwrap();
    assert_eq!(second.bytes, [0x82, 0xac]);
    let third = ring.read(&second.next_cursor, limit(3)).unwrap();
    assert_eq!(third.bytes, b"\n");
    assert!(
        ring.read(&third.next_cursor, limit(1))
            .unwrap()
            .bytes
            .is_empty()
    );
}

#[test]
fn overwrite_wrap_and_partial_reads_keep_exact_positions() {
    let mut ring = ByteRing::new(5).unwrap();
    let old = ring.tail_cursor();
    ring.append(b"abcd").unwrap();
    let first = ring.read(&old, limit(2)).unwrap();
    assert_eq!(first.bytes, b"ab");
    ring.append(b"efgh").unwrap();
    assert_eq!(ring.len(), 5);
    let chunk = ring.read(&first.next_cursor, limit(2)).unwrap();
    assert!(chunk.truncated);
    assert_eq!(chunk.bytes, b"de");
    let next = ring.read(&chunk.next_cursor, limit(2)).unwrap();
    assert!(!next.truncated);
    assert_eq!(next.bytes, b"fg");
    assert_eq!(ring.read(&next.next_cursor, limit(2)).unwrap().bytes, b"h");
    assert_eq!(ring.read(&old, limit(8192)).unwrap().bytes, b"defgh");
    let current_oldest = ring.oldest_cursor();
    assert!(!ring.read(&current_oldest, limit(1)).unwrap().truncated);
}

#[test]
fn oversized_append_retains_only_suffix_and_advances_full_input_length() {
    let mut ring = ByteRing::new(4).unwrap();
    let before = ring.tail_cursor();
    ring.append(b"abc").unwrap();
    let after_three = ring.tail_cursor();
    ring.append(b"0123456789").unwrap();
    assert_eq!(ring.len(), 4);
    for cursor in [&before, &after_three] {
        let chunk = ring.read(cursor, limit(2)).unwrap();
        assert!(chunk.truncated);
        assert_eq!(chunk.bytes, b"67");
        let next = ring.read(&chunk.next_cursor, limit(8192)).unwrap();
        assert!(!next.truncated);
        assert_eq!(next.bytes, b"89");
    }
    let tail = ring.tail_cursor();
    ring.append(b"XY").unwrap();
    let appended = ring.read(&tail, limit(8192)).unwrap();
    assert!(!appended.truncated);
    assert_eq!(appended.bytes, b"XY");
}

#[test]
fn foreign_and_reset_scopes_are_explicit_errors_including_empty_rings() {
    let mut first = ByteRing::new(3).unwrap();
    let second = ByteRing::new(3).unwrap();
    let cursor = first.tail_cursor();
    assert!(matches!(
        second.read(&cursor, limit(1)),
        Err(BufferError::ForeignCursor)
    ));
    first.append(b"abc").unwrap();
    let old_tail = first.tail_cursor();
    first.reset();
    assert!(first.is_empty());
    for old in [&cursor, &old_tail] {
        assert!(matches!(
            first.read(old, limit(1)),
            Err(BufferError::ResetCursor)
        ));
    }
    let fresh = first.tail_cursor();
    first.append(b"xyz").unwrap();
    assert_eq!(first.read(&fresh, limit(3)).unwrap().bytes, b"xyz");
    assert!(!first.read(&fresh, limit(3)).unwrap().truncated);
    first.reset();
    assert!(matches!(
        first.read(&fresh, limit(1)),
        Err(BufferError::ResetCursor)
    ));
}

#[test]
fn empty_append_and_tail_read_are_no_ops() {
    let mut ring = ByteRing::new(4).unwrap();
    let cursor = ring.tail_cursor();
    ring.append(b"").unwrap();
    let chunk = ring.read(&cursor, limit(8192)).unwrap();
    assert!(chunk.bytes.is_empty());
    assert!(!chunk.truncated);
    ring.append(b"ab").unwrap();
    let tail = ring.tail_cursor();
    ring.append(b"").unwrap();
    assert_eq!(ring.len(), 2);
    assert!(ring.read(&tail, limit(1)).unwrap().bytes.is_empty());
    assert_eq!(ring.read(&cursor, limit(2)).unwrap().bytes, b"ab");
}

#[test]
fn debug_never_contains_payload_bytes_or_cursor_identity() {
    let mut ring = ByteRing::new(64).unwrap();
    ring.append(b"SENSITIVE_PAYLOAD").unwrap();
    let cursor = ring.oldest_cursor();
    let chunk = ring.read(&cursor, limit(8192)).unwrap();
    for debug in [
        format!("{ring:?}"),
        format!("{cursor:?}"),
        format!("{chunk:?}"),
    ] {
        assert!(!debug.contains("SENSITIVE"));
        assert!(!debug.contains("83, 69, 78"));
        assert!(!debug.contains("0x"));
    }
    assert!(format!("{chunk:?}").contains("Untrusted"));
    assert!(chunk.is_untrusted());
}

#[test]
fn repeated_variable_appends_and_cursor_reads_match_an_absolute_byte_model() {
    for capacity in [1, 2, 3, 7, 16, 31] {
        let mut ring = ByteRing::new(capacity).unwrap();
        let mut history = Vec::new();
        let mut cursors = vec![(ring.tail_cursor(), 0)];
        for step in 0..64 {
            let input: Vec<u8> = (0..(step * 13 % 57))
                .map(|index| (step * 71 + index) as u8)
                .collect();
            ring.append(&input).unwrap();
            history.extend_from_slice(&input);
            let oldest = history.len().saturating_sub(capacity);
            assert_eq!(ring.len(), history.len().min(capacity));
            for (cursor, position) in &cursors {
                let count = step * 7 % 53 + 1;
                let start = (*position).max(oldest);
                let end = (start + count).min(history.len());
                let chunk = ring.read(cursor, limit(count as u64)).unwrap();
                assert_eq!(chunk.truncated, *position < oldest);
                assert_eq!(chunk.bytes, history[start..end]);
                let next = ring.read(&chunk.next_cursor, limit(8192)).unwrap();
                assert!(!next.truncated);
                assert_eq!(next.bytes, history[end..]);
            }
            cursors.push((ring.tail_cursor(), history.len()));
        }
    }
}
