use super::{Command, Endpoint, WorkerError, dispatch::State};
use crate::auth::{AuthTicket, Authenticator};
use dutkit_core::{
    clock::Clock,
    gateway::AccessContext,
    storage::{JournalError, StandChannelPermit, StandLease, StandLeaseState},
};
use dutkit_hardware::virtual_uart::{MAX_FRAME_BYTES, VirtualUart};
use dutkit_protocol::{ErrorCode, Id, TtlSeconds};
use std::{
    collections::HashMap,
    future::{Future, poll_fn},
    pin::pin,
    sync::{Arc, Mutex},
    task::Poll,
    time::{Duration, Instant},
};
use tokio::sync::watch;

const CHECK_INTERVAL: Duration = Duration::from_millis(100);
const MAX_CREDENTIAL_AGE: Duration = Duration::from_secs(1);
const MAX_STREAMS: usize = 64;

struct SendPermission {
    lease_until: Instant,
    credential_until: Instant,
}

type SendGate = Arc<Mutex<Option<SendPermission>>>;

pub(super) enum UartOperation {
    Start,
    Write(Vec<u8>),
}

/// One private capability for the HTTP transport. IDs received over the wire
/// cannot construct this handle or enqueue raw worker operations.
pub(crate) struct UartChannel {
    endpoint: Endpoint,
    permit: StandChannelPermit,
    closed: watch::Receiver<bool>,
    send_gate: SendGate,
}

impl UartChannel {
    pub(crate) async fn start(&self) -> Result<Vec<u8>, WorkerError> {
        self.io(UartOperation::Start).await
    }

    pub(crate) async fn write(&self, bytes: Vec<u8>) -> Result<Vec<u8>, WorkerError> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(JournalError::Domain(ErrorCode::InvalidArgument).into());
        }
        self.io(UartOperation::Write(bytes)).await
    }

    async fn io(&self, operation: UartOperation) -> Result<Vec<u8>, WorkerError> {
        self.endpoint
            .call(|reply| Command::UartIo(self.permit.clone(), operation, reply))
            .await
    }

    pub(crate) async fn closed(&self) {
        let mut closed = self.closed.clone();
        let _ = closed.wait_for(|closed| *closed).await;
    }

    /// Close synchronizes with individual nonblocking send polls, including a
    /// slow client's next flush. No mutex is held across an await.
    pub(crate) async fn send_while_open<T>(&self, send: impl Future<Output = T>) -> Option<T> {
        let mut send = pin!(send);
        poll_fn(|cx| match self.send_gate.lock() {
            Ok(open)
                if open.as_ref().is_some_and(|open| {
                    Instant::now() < open.lease_until.min(open.credential_until)
                }) =>
            {
                send.as_mut().poll(cx).map(Some)
            }
            _ => Poll::Ready(None),
        })
        .await
    }
}

struct LiveStream {
    members: Vec<Id>,
    ticket: AuthTicket,
    closed: watch::Sender<bool>,
    send_gate: SendGate,
    adapter: Option<VirtualUart>,
}

impl LiveStream {
    fn stop(&mut self) {
        *self.send_gate.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(adapter) = self.adapter.take() {
            adapter.close();
        }
        self.closed.send_replace(true);
    }
}

impl Drop for LiveStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Default)]
pub(super) struct Streams {
    channels: HashMap<StandChannelPermit, LiveStream>,
    next_check: Option<Instant>,
    credential_until: Option<Instant>,
}

#[cfg(target_os = "linux")]
impl Streams {
    pub(super) fn has_stream_for(&self, members: &[Id]) -> bool {
        self.channels
            .keys()
            .any(|permit| members.contains(permit.device_id()))
    }
}

impl<C: Clock> State<C> {
    pub(super) fn refresh_uart_credentials(&mut self) -> Result<(), WorkerError> {
        let started = Instant::now();
        self.refresh_file_credentials()?;
        self.uart.credential_until = Some(started + MAX_CREDENTIAL_AGE);
        Ok(())
    }

    fn fresh_uart_credentials(&self) -> Result<Instant, JournalError> {
        self.uart
            .credential_until
            .filter(|until| Instant::now() < *until)
            .ok_or(JournalError::Unavailable)
    }

    pub(super) fn register_uart(
        &mut self,
        context: &AccessContext,
        ticket: AuthTicket,
        endpoint: Endpoint,
        lease: &Id,
        device: &Id,
    ) -> Result<UartChannel, WorkerError> {
        if self.uart.channels.len() >= MAX_STREAMS {
            return Err(JournalError::Domain(ErrorCode::RateLimited).into());
        }
        self.refresh()?;
        let sample = Instant::now();
        let record = self.core.stand_get(context, lease)?;
        let lease_until = sample + record.expires_in;
        let members = record
            .interfaces
            .into_iter()
            .map(|interface| interface.device_id)
            .collect();
        let permit = self.core.stand_channel_opening(context, lease, device)?;
        // Nothing above this point accesses the adapter. Open and publish the
        // result in the same worker turn before returning HTTP Upgrade.
        let opened = (|| {
            self.core.stand_channel_authorize(context, &permit)?;
            let credential_until = self.fresh_uart_credentials()?;
            let entry = self
                .entries
                .get(device.as_str())
                .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
            let adapter = entry
                .adapter
                .as_ref()
                .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?
                .open_virtual_uart(&entry.identity)
                .map_err(JournalError::from)?;
            if let Err(error) = self.core.stand_channel_opened(context, &permit) {
                adapter.close();
                return Err(error);
            }
            Ok((adapter, credential_until))
        })();
        let (adapter, credential_until) = match opened {
            Ok(adapter) => adapter,
            Err(error) => {
                // The in-memory open is either not performed or synchronously
                // consumed above. Failed persistence leaves the durable block.
                self.core.stand_channel_confirm_stopped(&permit)?;
                return Err(error.into());
            }
        };
        let (closed, receive_closed) = watch::channel(false);
        let send_gate = Arc::new(Mutex::new(Some(SendPermission {
            lease_until,
            credential_until,
        })));
        self.uart.channels.insert(
            permit.clone(),
            LiveStream {
                members,
                ticket,
                closed,
                send_gate: send_gate.clone(),
                adapter: Some(adapter),
            },
        );
        self.uart.next_check = Some(Instant::now());
        Ok(UartChannel {
            endpoint,
            permit,
            closed: receive_closed,
            send_gate,
        })
    }

    pub(super) fn uart_io(
        &mut self,
        auth: Option<&Authenticator>,
        permit: &StandChannelPermit,
        operation: UartOperation,
    ) -> Result<Vec<u8>, WorkerError> {
        let channel = self
            .uart
            .channels
            .get(permit)
            .ok_or(JournalError::Domain(ErrorCode::LeaseExpired))?;
        let ticket = channel.ticket.clone();
        // A dropped request may already be queued. Skip it if the transport
        // is gone. The permit can never address a replacement session.
        if channel.closed.is_closed() {
            return Err(WorkerError::Closed);
        }
        let authorized = self.refresh_uart_credentials().and_then(|()| {
            auth.ok_or_else(|| JournalError::Unavailable.into())
                .and_then(|auth| {
                    auth.dispatch(&ticket, |context| {
                        self.perform_uart(context, permit, operation)
                    })
                    .map_err(super::authenticated::auth_error)
                })
        });
        match authorized {
            Ok(result) => result,
            Err(error) => {
                self.revoke_uart_lease(permit);
                Err(error)
            }
        }
    }

    fn perform_uart(
        &mut self,
        context: &AccessContext,
        permit: &StandChannelPermit,
        operation: UartOperation,
    ) -> Result<Vec<u8>, WorkerError> {
        self.core.stand_channel_authorize(context, permit)?;
        self.fresh_uart_credentials()?;
        let adapter = self
            .uart
            .channels
            .get_mut(permit)
            .and_then(|channel| channel.adapter.as_mut())
            .ok_or(JournalError::Unavailable)?;
        match operation {
            UartOperation::Start => adapter
                .read_ready()
                .map(<[u8]>::to_vec)
                .ok_or_else(|| JournalError::Unavailable.into()),
            UartOperation::Write(bytes) => {
                Ok(adapter.loopback(&bytes).map_err(JournalError::from)?)
            }
        }
    }

    pub(super) fn next_uart_check(&self) -> Option<Instant> {
        self.uart.next_check
    }

    pub(super) fn maintain_uart(&mut self, auth: Option<&Authenticator>, now: Instant) {
        if self.stand_members.is_empty() || self.uart.next_check.is_some_and(|next| now < next) {
            return;
        }
        self.uart.next_check = Some(now + CHECK_INTERVAL);
        if self.stand_tick_uart(auth).is_err() {
            // A poisoned journal cannot authorize I/O or handoff. Drop even
            // the transport capability; unresolved rows survive for recovery.
            self.uart.channels.clear();
        }
    }

    fn stand_tick_uart(&mut self, auth: Option<&Authenticator>) -> Result<(), JournalError> {
        let candidates = self.core.stand_tick()?;
        if candidates.is_empty() {
            return Ok(());
        }
        let credential_until = self
            .refresh_uart_credentials()
            .ok()
            .and_then(|()| self.fresh_uart_credentials().ok());
        for candidate in candidates {
            let permit = &candidate.permit;
            let Some(channel) = self.uart.channels.get(permit) else {
                // A missing worker record cannot supply stop evidence.
                self.core.stand_channel_uncertain(permit)?;
                continue;
            };
            if candidate.stop_required {
                let _ = self.stop_uart_channel(permit);
            } else if credential_until.is_none()
                || auth.is_none_or(|auth| auth.dispatch(&channel.ticket, |_| ()).is_err())
            {
                self.revoke_uart_lease(permit);
            } else if channel.closed.is_closed() {
                let _ = self.stop_uart_channel(permit);
            } else if let Ok(mut gate) = channel.send_gate.lock() {
                if let Some((gate, until)) = gate.as_mut().zip(credential_until) {
                    gate.credential_until = until;
                }
            }
        }
        Ok(())
    }

    fn revoke_uart_lease(&mut self, permit: &StandChannelPermit) {
        let _ = self.core.stand_channel_revoke(permit);
        let _ = self.stop_lease_channels(permit.lease_id());
    }

    pub(super) fn renew_stand(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
        ttl: TtlSeconds,
    ) -> Result<StandLease, WorkerError> {
        let sample = Instant::now();
        let lease = self.core.stand_renew(context, lease_id, ttl)?;
        for (permit, channel) in &self.uart.channels {
            if permit.lease_id() == lease_id
                && let Ok(mut gate) = channel.send_gate.lock()
                && let Some(open) = gate.as_mut()
            {
                open.lease_until = sample + lease.expires_in;
            }
        }
        Ok(lease)
    }

    pub(super) fn release_stand(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
    ) -> Result<StandLease, WorkerError> {
        let lease = self.core.stand_release(context, lease_id)?;
        if matches!(
            lease.state,
            StandLeaseState::Revoking | StandLeaseState::RecoveryRequired
        ) {
            self.stop_lease_channels(lease_id)?;
            let lease = self.core.stand_get(context, lease_id)?;
            if matches!(
                lease.state,
                StandLeaseState::Revoking | StandLeaseState::RecoveryRequired
            ) {
                return Err(JournalError::Domain(ErrorCode::OutcomeUnknown).into());
            }
            return Ok(lease);
        }
        Ok(lease)
    }

    fn stop_lease_channels(&mut self, lease: &Id) -> Result<(), WorkerError> {
        let permits: Vec<_> = self
            .uart
            .channels
            .keys()
            .filter(|permit| permit.lease_id() == lease)
            .cloned()
            .collect();
        let mut result = Ok(());
        for permit in permits {
            result = result.and(self.stop_uart_channel(&permit));
        }
        result
    }

    fn stop_uart_channel(&mut self, permit: &StandChannelPermit) -> Result<(), WorkerError> {
        let Some(mut channel) = self.uart.channels.remove(permit) else {
            return Ok(());
        };
        let closing = self.core.stand_channel_closing(permit);
        channel.stop();
        closing?;
        if self.confirm_group_stopped(&channel.members).is_err() {
            self.core.stand_channel_uncertain(permit)?;
            return Err(JournalError::Domain(ErrorCode::OutcomeUnknown).into());
        }
        self.core.stand_channel_confirm_stopped(permit)?;
        Ok(())
    }

    pub(super) fn stop_uart(&mut self) {
        let permits: Vec<_> = self.uart.channels.keys().cloned().collect();
        for permit in permits {
            let _ = self.stop_uart_channel(&permit);
        }
    }
}
