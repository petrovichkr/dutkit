use super::{RequestAccess, error_response, service::worker_error};
use crate::worker::UartChannel;
use axum::{
    body::to_bytes,
    extract::{
        FromRequestParts, Path, Request,
        rejection::PathRejection,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use dutkit_hardware::virtual_uart::MAX_FRAME_BYTES;
use dutkit_protocol::{ErrorCode, Id};
use std::time::Duration;

const SEND_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) async fn upgrade(
    path: Result<Path<(Id, Id)>, PathRejection>,
    request: Request,
) -> Response {
    let access = request
        .extensions()
        .get::<RequestAccess>()
        .expect("guarded route")
        .clone();
    let request_id = access.request_id;
    let Ok(Path((lease, device))) = path else {
        return error_response(ErrorCode::InvalidArgument, request_id);
    };
    let (mut parts, body) = request.into_parts();
    if parts.uri.query().is_some()
        || !matches!(to_bytes(body, 0).await, Ok(bytes) if bytes.is_empty())
    {
        return error_response(ErrorCode::InvalidArgument, request_id);
    }
    let Ok(upgrade) = WebSocketUpgrade::from_request_parts(&mut parts, &()).await else {
        return error_response(ErrorCode::InvalidArgument, request_id);
    };
    let channel = match access
        .client
        .open_uart(request_id.clone(), lease, device)
        .await
    {
        Ok(channel) => channel,
        Err(error) => return error_response(worker_error(error), request_id),
    };
    upgrade
        .read_buffer_size(MAX_FRAME_BYTES)
        .write_buffer_size(0)
        .max_write_buffer_size(MAX_FRAME_BYTES * 2)
        .max_frame_size(MAX_FRAME_BYTES)
        .max_message_size(MAX_FRAME_BYTES)
        .on_upgrade(move |mut socket| async move {
            // Cancel even while a socket send or a worker reply is pending.
            tokio::select! {
                biased;
                _ = channel.closed() => {}
                _ = forward(&mut socket, &channel) => {}
            }
        })
}

async fn forward(socket: &mut WebSocket, channel: &UartChannel) -> Option<()> {
    let ready = channel.start().await.ok()?;
    send(socket, channel, ready).await?;
    while let Some(Ok(message)) = socket.recv().await {
        match message {
            Message::Binary(bytes) if !bytes.is_empty() => {
                let response = channel.write(bytes.to_vec()).await.ok()?;
                send(socket, channel, response).await?;
            }
            Message::Binary(_) | Message::Ping(_) | Message::Pong(_) => {}
            Message::Close(_) | Message::Text(_) => break,
        }
    }
    Some(())
}

async fn send(socket: &mut WebSocket, channel: &UartChannel, bytes: Vec<u8>) -> Option<()> {
    tokio::time::timeout(
        SEND_TIMEOUT,
        channel.send_while_open(socket.send(Message::Binary(bytes.into()))),
    )
    .await
    .ok()??
    .ok()
}
