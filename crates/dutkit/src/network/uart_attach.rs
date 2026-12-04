//! One approved WebSocket bridged to a freshly allocated local Linux PTY.
use super::{api_diagnostic, diagnostic, http_status};
use async_io::Async;
use dutkit_protocol::{ApiResponse, ErrorCode, Id};
use futures_util::{SinkExt, StreamExt};
use reqwest::Url;
use rustix::{
    fs::{AtFlags, Mode, OFlags, chmodat, fstat, fstatfs, open, statat},
    process::geteuid,
    pty::{OpenptFlags, ioctl_tiocgptpeer, openpt, ptsname, unlockpt},
    termios::{OptionalActions, tcgetattr, tcsetattr},
};
use std::{
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    sync::mpsc,
    time::{Instant, timeout_at},
};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{
        Error as WsError, Message,
        client::IntoClientRequest,
        handshake::client::Response,
        http::{HeaderValue, header},
        protocol::WebSocketConfig,
    },
};

const PTY_CHUNK: usize = 4096;
const MAX_MESSAGE_BYTES: usize = 4096;
const PTY_QUEUE_MESSAGES: usize = 4;
const MAX_REJECTION_BYTES: usize = 8192;

enum AttachError {
    Endpoint,
    Connect,
    UnknownAdmission,
    Rejected(ErrorCode),
    Pty,
    Stream,
    PtyBackpressure,
}

pub(super) async fn run(base: &Url, token: &str, lease: &Id, device: &Id, timeout: Duration) -> u8 {
    let result = tokio::select! {
        result = attach(base, token, lease, device, Instant::now() + timeout) => result,
        _ = tokio::signal::ctrl_c() => return diagnostic(130, "UART attach interrupted"),
    };
    match result {
        Ok(()) => 0,
        Err(AttachError::Endpoint) => diagnostic(2, "invalid UART endpoint"),
        Err(AttachError::Connect) => diagnostic(5, "UART transport unavailable"),
        Err(AttachError::UnknownAdmission) => diagnostic(
            8,
            "OUTCOME_UNKNOWN: UART admission response unavailable or invalid; inspect lease state",
        ),
        Err(AttachError::Rejected(code)) => api_diagnostic(code),
        Err(AttachError::Pty) => diagnostic(1, "local UART PTY unavailable"),
        Err(AttachError::Stream) => {
            let lease_id = lease.as_str();
            let lookup = if lease_id.contains(token) {
                "replace uart attach with stand lease get and pass the original --lease value \
                 as the lease ID after --"
                    .to_owned()
            } else {
                format!("replace the uart attach subcommand with: stand lease get -- {lease_id}")
            };
            diagnostic(
                5,
                &format!(
                    "UART stream closed unexpectedly; cause unknown. \
                     To check the lease (read-only), keep the original DUTKIT_TOKEN_FILE setting \
                     and put the original global options (including --endpoint and --token-file) \
                     before the subcommand. Then {lookup}"
                ),
            )
        }
        Err(AttachError::PtyBackpressure) => diagnostic(5, "local UART terminal fell behind"),
    }
}

async fn attach(
    base: &Url,
    token: &str,
    lease: &Id,
    device: &Id,
    deadline: Instant,
) -> Result<(), AttachError> {
    let host = base.host_str().ok_or(AttachError::Endpoint)?;
    let port = base.port_or_known_default().ok_or(AttachError::Endpoint)?;
    let mut request = format!(
        "ws://{host}:{port}/api/v1/stand-leases/{}/uart/{}",
        lease.as_str(),
        device.as_str()
    )
    .into_client_request()
    .map_err(|_| AttachError::Endpoint)?;
    let mut bearer =
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| AttachError::Endpoint)?;
    bearer.set_sensitive(true);
    request.headers_mut().insert(header::AUTHORIZATION, bearer);

    // Resolve localhost ourselves, so a hosts-file/DNS change cannot redirect
    // the bearer. This socket has no proxy and the handshake follows no redirect.
    let localhost = [
        SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
    ];
    let literal;
    let addresses: &[SocketAddr] = if host == "localhost" {
        &localhost
    } else {
        literal = [request
            .uri()
            .authority()
            .and_then(|authority| authority.as_str().parse::<SocketAddr>().ok())
            .filter(|address| address.ip().is_loopback())
            .ok_or(AttachError::Endpoint)?];
        &literal
    };
    let mut tcp = timeout_at(deadline, TcpStream::connect(addresses))
        .await
        .map_err(|_| AttachError::Connect)?
        .map_err(|_| AttachError::Connect)?;
    let config = WebSocketConfig::default()
        .read_buffer_size(PTY_CHUNK)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * MAX_MESSAGE_BYTES)
        .max_frame_size(Some(MAX_MESSAGE_BYTES))
        .max_message_size(Some(MAX_MESSAGE_BYTES));
    let upgrade = timeout_at(
        deadline,
        client_async_with_config(request, &mut tcp, Some(config)),
    )
    .await
    .map_err(|_| AttachError::UnknownAdmission)?;
    let socket = match upgrade {
        Ok((socket, _)) => socket,
        Err(WsError::Http(response)) => {
            return Err(timeout_at(deadline, read_rejection(*response, &mut tcp))
                .await
                .unwrap_or(AttachError::UnknownAdmission));
        }
        Err(_) => return Err(AttachError::UnknownAdmission),
    };

    let (master, _slave, path) = open_pty().map_err(|_| AttachError::Pty)?;
    writeln!(io::stderr().lock(), "{}", path.display()).map_err(|_| AttachError::Pty)?;
    bridge(socket, &master).await
}

async fn read_rejection(response: Response, tcp: &mut TcpStream) -> AttachError {
    // Tungstenite returns the body bytes that arrived with the headers. Read
    // only the remaining advertised bytes under the original request deadline.
    let (parts, body) = response.into_parts();
    let Some(length) = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<usize>().ok())
        .filter(|length| *length <= MAX_REJECTION_BYTES)
    else {
        return AttachError::UnknownAdmission;
    };
    let mut body = body.unwrap_or_default();
    let received = body.len();
    if received > length || parts.headers.contains_key(header::TRANSFER_ENCODING) {
        return AttachError::UnknownAdmission;
    }
    body.resize(length, 0);
    if tcp.read_exact(&mut body[received..]).await.is_err() {
        return AttachError::UnknownAdmission;
    }
    let code = serde_json::from_slice::<ApiResponse<()>>(&body)
        .ok()
        .and_then(|response| response.error_code())
        .filter(|code| http_status(*code) == parts.status.as_u16());
    code.map_or(AttachError::UnknownAdmission, AttachError::Rejected)
}

fn open_pty() -> io::Result<(Async<OwnedFd>, OwnedFd, PathBuf)> {
    let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
    let master = openpt(flags)?;
    let name = ptsname(&master, Vec::new())?;
    let path = PathBuf::from(name.to_str().map_err(io::Error::other)?);
    let directory = Path::new("/dev/pts");
    let slave_name = path.strip_prefix(directory).map_err(io::Error::other)?;
    let devpts = open(
        directory,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    if fstatfs(&devpts)?.f_type != 0x1cd1 {
        return Err(io::Error::other("invalid local PTY filesystem"));
    }
    // Tighten the slave while it is still kernel-locked, before another UID
    // could open it with the devpts mount's default mode (often 0620).
    chmodat(
        &devpts,
        slave_name,
        Mode::RUSR | Mode::WUSR,
        AtFlags::empty(),
    )?;
    unlockpt(&master)?;
    let slave = ioctl_tiocgptpeer(&master, flags)?;
    let stat = fstat(&slave)?;
    let named = statat(&devpts, slave_name, AtFlags::SYMLINK_NOFOLLOW)?;
    if stat.st_uid != geteuid().as_raw()
        || stat.st_mode & 0o7777 != 0o600
        || stat.st_dev != named.st_dev
        || stat.st_ino != named.st_ino
    {
        return Err(io::Error::other("invalid local PTY ownership or mode"));
    }
    let mut settings = tcgetattr(&slave)?;
    settings.make_raw();
    tcsetattr(&slave, OptionalActions::Now, &settings)?;
    // Retain the slave while waiting for a terminal to open it. Otherwise
    // Linux reports EIO on master reads before the terminal is attached.
    Ok((Async::new(master)?, slave, path))
}

async fn bridge(
    socket: WebSocketStream<&mut TcpStream>,
    master: &Async<OwnedFd>,
) -> Result<(), AttachError> {
    let (mut outgoing, mut incoming) = socket.split();
    let (to_pty, mut pending) = mpsc::channel(PTY_QUEUE_MESSAGES);
    let read_socket = async {
        while let Some(message) = incoming.next().await {
            match message.map_err(|_| AttachError::Stream)? {
                Message::Binary(bytes) => {
                    // Fail closed on overflow so a blocked PTY cannot prevent
                    // detection of the remote close or grow memory without bound.
                    to_pty
                        .try_send(bytes)
                        .map_err(|_| AttachError::PtyBackpressure)?;
                    tokio::task::yield_now().await;
                }
                Message::Close(_) => return Ok(()),
                // Tungstenite responds to ping automatically.
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Text(_) | Message::Frame(_) => return Err(AttachError::Stream),
            }
        }
        Ok(())
    };
    let write_pty = async {
        while let Some(bytes) = pending.recv().await {
            let mut rest = bytes.as_ref();
            while !rest.is_empty() {
                let count = master
                    .write_with(|fd| rustix::io::write(fd, rest).map_err(io::Error::from))
                    .await
                    .map_err(|_| AttachError::Pty)?;
                if count == 0 {
                    return Err(AttachError::Pty);
                }
                rest = &rest[count..];
            }
        }
        Ok(())
    };
    let read_pty = async {
        let mut bytes = [0; PTY_CHUNK];
        loop {
            let count = master
                .read_with(|fd| rustix::io::read(fd, &mut bytes).map_err(io::Error::from))
                .await
                .map_err(|_| AttachError::Pty)?;
            if count == 0 {
                return Ok(());
            }
            outgoing
                .send(Message::binary(bytes[..count].to_vec()))
                .await
                .map_err(|_| AttachError::Stream)?;
        }
    };
    tokio::select! {
        result = read_socket => result,
        result = write_pty => result,
        result = read_pty => result,
    }
}
