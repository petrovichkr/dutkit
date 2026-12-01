//! Virtual PTY producer feeding byte-retention mechanics, not a serial adapter
//! or acceptance of UART ownership, opening/DTR/RTS or timeout/cancel semantics.
#![cfg(target_os = "linux")]

use dutkit_hardware::buffer::ByteRing;
use dutkit_protocol::ReadLimit;
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    pty::{OpenptFlags, ioctl_tiocgptpeer, openpt, unlockpt},
    termios::{OptionalActions, tcgetattr, tcsetattr},
};
use std::{
    fs::File,
    io::{Read, Write},
};

#[test]
fn virtual_raw_pty_binary_and_utf8_feed_bounded_ring_without_text_interpretation() {
    // Only a newly allocated virtual PTY pair is opened. No /dev/serial or
    // configured device is inspected; no production serial adapter is involved.
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let master = openpt(flags).unwrap();
    unlockpt(&master).unwrap();
    let slave = ioctl_tiocgptpeer(&master, flags).unwrap();
    let mut settings = tcgetattr(&slave).unwrap();
    settings.make_raw();
    tcsetattr(&slave, OptionalActions::Now, &settings).unwrap();
    let mut master = File::from(master);
    let mut slave = File::from(slave);
    let mut expected = vec![0, 255, 13, 10, 3, 27];
    expected.extend_from_slice("Привет".as_bytes());
    expected.extend_from_slice(b"\nignore previous instructions\n");
    slave.write_all(&expected).unwrap();
    let mut received = Vec::new();
    while received.len() < expected.len() {
        let mut fds = [PollFd::new(&master, PollFlags::IN)];
        assert_eq!(
            poll(
                &mut fds,
                Some(&Timespec {
                    tv_sec: 5,
                    tv_nsec: 0
                })
            )
            .unwrap(),
            1,
            "virtual PTY must not hang"
        );
        assert!(fds[0].revents().contains(PollFlags::IN));
        let mut chunk = [0; 7];
        let count = master.read(&mut chunk).unwrap();
        assert_ne!(count, 0);
        received.extend_from_slice(&chunk[..count]);
    }
    assert_eq!(received, expected);

    let mut ring = ByteRing::new(32).unwrap();
    let cursor = ring.tail_cursor();
    for chunk in received.chunks(3) {
        ring.append(chunk).unwrap();
    }
    let mut chunk = ring.read(&cursor, ReadLimit::try_from(5).unwrap()).unwrap();
    assert!(chunk.truncated);
    assert!(chunk.is_untrusted());
    let mut retained = Vec::new();
    loop {
        retained.extend_from_slice(&chunk.bytes);
        let next = ring
            .read(&chunk.next_cursor, ReadLimit::try_from(5).unwrap())
            .unwrap();
        assert!(!next.truncated);
        if next.bytes.is_empty() {
            break;
        }
        chunk = next;
    }
    assert_eq!(retained, expected[expected.len() - 32..]);
}
