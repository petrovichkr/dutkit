#![cfg(target_os = "linux")]

use async_io::Async;
use futures_util::{SinkExt, StreamExt};
use rustix::fs::{Mode, OFlags, open};
use std::{
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
    time::{Duration, timeout},
};
use tokio_tungstenite::{
    WebSocketStream, accept_hdr_async,
    tungstenite::{Message, handshake::server},
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const ROUTE: &str = "/api/v1/stand-leases/lease-1/uart/mock-uart";
const DEADLINE: Duration = Duration::from_secs(5);

fn client(listener: &TcpListener, temp: &tempfile::TempDir) -> Child {
    let token_path = temp.path().join("token");
    let mut options = std::fs::OpenOptions::new();
    options
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&token_path)
        .unwrap()
        .write_all(TOKEN.as_bytes())
        .unwrap();
    Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args([
            "--endpoint",
            &format!("http://localhost:{}", listener.local_addr().unwrap().port()),
            "--timeout",
            "3",
            "uart",
            "attach",
            "mock-uart",
            "--lease",
            "lease-1",
        ])
        .env("DUTKIT_TOKEN_FILE", token_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

async fn upgrade(listener: &TcpListener) -> WebSocketStream<TcpStream> {
    let (tcp, _) = timeout(DEADLINE, listener.accept()).await.unwrap().unwrap();
    let host = format!("localhost:{}", listener.local_addr().unwrap().port());
    timeout(
        DEADLINE,
        accept_hdr_async(
            tcp,
            |request: &server::Request, response: server::Response| {
                assert_eq!(request.uri().path_and_query().unwrap(), ROUTE);
                assert!(request.headers()["authorization"] == format!("Bearer {TOKEN}"));
                assert_eq!(request.headers()["host"], host);
                assert!(!request.headers().contains_key("origin"));
                Ok(response)
            },
        ),
    )
    .await
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn attach_bridges_raw_bytes_and_hangs_up_the_slave_on_disconnect() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut child = client(&listener, &temp);
    let mut socket = upgrade(&listener).await;
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut path = String::new();
    timeout(DEADLINE, stderr.read_line(&mut path))
        .await
        .unwrap()
        .unwrap();
    let path = Path::new(path.trim());
    assert_eq!(path.parent(), Some(Path::new("/dev/pts")));
    assert_eq!(
        path.metadata().unwrap().permissions().mode() & 0o7777,
        0o600
    );
    let slave =
        Async::new(open(path, OFlags::RDWR | OFlags::NOCTTY, Mode::empty()).unwrap()).unwrap();
    let from_server = [0xff, 0, b'\r', b'\n', 3];
    let from_terminal = [0, 0xfe, b'\n', b'\r', 0x11];
    timeout(DEADLINE, async {
        socket
            .send(Message::binary(from_server.to_vec()))
            .await
            .unwrap();
        let mut received = [0; 5];
        let mut offset = 0;
        while offset < received.len() {
            let count = slave
                .read_with(|fd| rustix::io::read(fd, &mut received[offset..]).map_err(Into::into))
                .await
                .unwrap();
            assert_ne!(count, 0);
            offset += count;
        }
        assert_eq!(received, from_server);
        assert_eq!(
            slave
                .write_with(|fd| rustix::io::write(fd, &from_terminal).map_err(Into::into))
                .await
                .unwrap(),
            from_terminal.len()
        );
        let mut received = Vec::new();
        while received.len() < from_terminal.len() {
            let frame = socket.next().await.unwrap().unwrap();
            assert!(frame.is_binary());
            received.extend(frame.into_data());
        }
        assert_eq!(received, from_terminal);
    })
    .await
    .unwrap();

    // The daemon can tear down TCP without waiting for a WebSocket close ACK.
    drop(socket);
    let output = timeout(DEADLINE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert!(output.stdout.is_empty());
    let mut diagnostic = String::new();
    stderr.read_to_string(&mut diagnostic).await.unwrap();
    assert_eq!(
        diagnostic,
        "dutkit: UART stream closed unexpectedly; cause unknown. \
         To check the lease (read-only), keep the original DUTKIT_TOKEN_FILE setting \
         and put the original global options (including --endpoint and --token-file) \
         before the subcommand. Then replace the uart attach subcommand with: stand lease get -- lease-1\n"
    );
    assert!(
        timeout(Duration::from_millis(100), listener.accept())
            .await
            .is_err(),
        "attach made another connection after the stream closed"
    );
    let stale_write = rustix::io::write(slave.get_ref(), b"old session");
    assert_eq!(stale_write, Err(rustix::io::Errno::IO));
}

#[tokio::test]
async fn attach_keeps_only_the_domain_code_from_a_rejected_upgrade() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let child = client(&listener, &temp);
    timeout(DEADLINE, async {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut tcp = BufReader::new(tcp);
        loop {
            let mut line = String::new();
            assert_ne!(tcp.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
        }
        let body = format!(
            r#"{{"ok":false,"request_id":"rejected","error":{{"code":"LEASE_EXPIRED","message":"{TOKEN}","retryable":false}}}}"#
        );
        tcp.get_mut()
            .write_all(
                format!(
                    "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        // The rejected body can arrive separately from the response headers.
        tcp.get_mut().write_all(body.as_bytes()).await.unwrap();
        tcp.get_mut().shutdown().await.unwrap();
    })
    .await
    .unwrap();
    let output = timeout(DEADLINE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(4));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"dutkit: \"LEASE_EXPIRED\": lease expired\n");
}

#[tokio::test]
async fn attach_closes_when_the_terminal_cannot_keep_up() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let temp = tempfile::tempdir().unwrap();
    let child = client(&listener, &temp);
    let mut socket = upgrade(&listener).await;
    timeout(DEADLINE, async {
        // No terminal is reading the PTY; exhaust the kernel and client buffers.
        for _ in 0..64 {
            if socket
                .send(Message::binary(vec![0xff; 4096]))
                .await
                .is_err()
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    let output = timeout(DEADLINE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert!(output.stdout.is_empty());
    let stderr = std::str::from_utf8(&output.stderr).unwrap();
    let (path, diagnostic) = stderr.split_once('\n').unwrap();
    assert_eq!(diagnostic, "dutkit: local UART terminal fell behind\n");
    assert_eq!(Path::new(path).parent(), Some(Path::new("/dev/pts")));
}
