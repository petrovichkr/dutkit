//! Credential-bound worker surface for future handlers. No AccessContext, owner,
//! role, control hooks, or authenticator can be supplied in a client request.
//! MockClient remains trusted-local/test-only and must not be used by transports.
use super::{
    Command, Endpoint, FixtureRead, FixtureReadRequest, PendingRead, Reply, WorkerError,
    dispatch::State,
};
use crate::auth::{AuthError, AuthTicket, Authenticator, Credential};
use dutkit_core::{
    clock::Clock,
    gateway::{AccessContext, DeviceView, LeaseGrant},
    storage::{JobRecord, JournalError},
};
use dutkit_protocol::{
    AcquireRequest, DebugStatusOutput, DeviceKind, ErrorCode, Id, ReadLogsOutput, ReadLogsRequest,
    TestExchangeRequest, TtlSeconds,
};

/// Bound by trusted worker ownership to its fixed authority and one credential.
/// The underlying Endpoint uses the same bounded mailbox as local commands.
#[derive(Clone)]
pub struct AuthenticatedClient {
    endpoint: Endpoint,
    auth: Authenticator,
    credential: Credential,
}

impl std::fmt::Debug for AuthenticatedClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthenticatedClient([REDACTED])")
    }
}

impl AuthenticatedClient {
    pub async fn debug_status(
        &self,
        request_id: Id,
        device_id: Id,
    ) -> Result<DebugStatusOutput, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| {
                Command::Authenticated(AuthCommand::DebugStatus(ticket, device_id, reply))
            })
            .await
    }
    pub async fn test_exchange(
        &self,
        request_id: Id,
        request: TestExchangeRequest,
    ) -> Result<JobRecord, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Exchange(ticket, request, reply)))
            .await
    }
    pub async fn read_logs(
        &self,
        request_id: Id,
        request: ReadLogsRequest,
    ) -> Result<ReadLogsOutput, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Logs(ticket, request, reply)))
            .await
    }
    pub(super) fn new(
        endpoint: Endpoint,
        auth: Authenticator,
        credential: Credential,
    ) -> Result<Self, WorkerError> {
        auth.validate(&credential).map_err(auth_error)?;
        Ok(Self {
            endpoint,
            auth,
            credential,
        })
    }

    fn ticket(&self, request_id: Id) -> Result<AuthTicket, WorkerError> {
        self.auth
            .ticket(&self.credential, request_id)
            .map_err(auth_error)
    }

    pub async fn list_devices(
        &self,
        request_id: Id,
        kind: Option<DeviceKind>,
    ) -> Result<Vec<DeviceView>, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::List(ticket, kind, reply)))
            .await
    }

    pub async fn get_device(
        &self,
        request_id: Id,
        device_id: Id,
    ) -> Result<DeviceView, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Get(ticket, device_id, reply)))
            .await
    }

    pub async fn acquire(
        &self,
        request_id: Id,
        request: AcquireRequest,
    ) -> Result<LeaseGrant, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Acquire(ticket, request, reply)))
            .await
    }

    pub async fn renew(
        &self,
        request_id: Id,
        lease_id: Id,
        ttl: TtlSeconds,
    ) -> Result<LeaseGrant, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Renew(ticket, lease_id, ttl, reply)))
            .await
    }

    pub async fn release(&self, request_id: Id, lease_id: Id) -> Result<(), WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Release(ticket, lease_id, reply)))
            .await
    }

    /// Nonblocking bounded admission. Dropping the pending reply never cancels,
    /// stops, or replays work; successful admission is not dispatch authority.
    pub fn submit_read(
        &self,
        request_id: Id,
        request: FixtureReadRequest,
    ) -> Result<PendingRead, WorkerError> {
        let ticket = self.ticket(request_id)?;
        Ok(PendingRead {
            reply: self.endpoint.submit(|reply| {
                Command::Authenticated(AuthCommand::Read(ticket, request, reply))
            })?,
        })
    }

    pub async fn read(
        &self,
        request_id: Id,
        request: FixtureReadRequest,
    ) -> Result<FixtureRead, WorkerError> {
        self.submit_read(request_id, request)?.receive().await
    }

    pub async fn job(&self, request_id: Id, job_id: Id) -> Result<JobRecord, WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Job(ticket, job_id, reply)))
            .await
    }

    pub async fn cancel(&self, request_id: Id, job_id: Id) -> Result<(), WorkerError> {
        let ticket = self.ticket(request_id)?;
        self.endpoint
            .call(|reply| Command::Authenticated(AuthCommand::Cancel(ticket, job_id, reply)))
            .await
    }
}

/// Entirely typed internal commands, never deserialized transport arguments.
pub(super) enum AuthCommand {
    DebugStatus(AuthTicket, Id, Reply<DebugStatusOutput>),
    Exchange(AuthTicket, TestExchangeRequest, Reply<JobRecord>),
    List(AuthTicket, Option<DeviceKind>, Reply<Vec<DeviceView>>),
    Get(AuthTicket, Id, Reply<DeviceView>),
    Acquire(AuthTicket, AcquireRequest, Reply<LeaseGrant>),
    Renew(AuthTicket, Id, TtlSeconds, Reply<LeaseGrant>),
    Release(AuthTicket, Id, Reply<()>),
    Read(AuthTicket, FixtureReadRequest, Reply<FixtureRead>),
    Logs(AuthTicket, ReadLogsRequest, Reply<ReadLogsOutput>),
    Job(AuthTicket, Id, Reply<JobRecord>),
    Cancel(AuthTicket, Id, Reply<()>),
}

impl AuthCommand {
    /// Runs on the worker thread. Authentication covers the WHOLE synchronous
    /// core/read/settlement turn, before even queuing a core job or touching I/O.
    pub(super) fn run<C: Clock>(self, state: &mut State<C>, auth: &Authenticator) {
        match self {
            Self::DebugStatus(ticket, device, reply) => {
                dispatch_reply(auth, ticket, reply, |ctx| state.debug_status(ctx, &device))
            }
            Self::Exchange(ticket, request, reply) => {
                let result = auth
                    .dispatch(&ticket, |ctx| state.queue_exchange(ctx, request))
                    .map_err(auth_error)
                    .and_then(|result| result);
                let result = result.map(|grant| {
                    if grant.created {
                        state
                            .pending_exchanges
                            .push_back(super::exchange::PendingExchange {
                                ticket,
                                job: grant.job.clone(),
                            });
                    }
                    grant.job
                });
                let _ = reply.send(result);
                #[cfg(test)]
                state.at(super::dispatch::Stage::ExchangeQueued);
            }
            Self::List(ticket, kind, reply) => dispatch_reply(auth, ticket, reply, |ctx| {
                state.core.list_devices(ctx, kind).map_err(Into::into)
            }),
            Self::Get(ticket, device, reply) => dispatch_reply(auth, ticket, reply, |ctx| {
                state.core.get_device(ctx, &device).map_err(Into::into)
            }),
            Self::Acquire(ticket, request, reply) => {
                let captured = ticket.clone();
                dispatch_reply(auth, ticket, reply, |ctx| {
                    state.acquire_logs(
                        ctx,
                        request,
                        super::collector::Authority::Authenticated(captured),
                    )
                })
            }
            Self::Renew(ticket, lease, ttl, reply) => dispatch_reply(auth, ticket, reply, |ctx| {
                state.core.renew(ctx, &lease, ttl).map_err(Into::into)
            }),
            Self::Release(ticket, lease, reply) => {
                dispatch_reply(auth, ticket, reply, |ctx| state.release_logs(ctx, &lease))
            }
            Self::Read(ticket, request, reply) => {
                dispatch_reply(auth, ticket, reply, |ctx| state.read(ctx, request))
            }
            Self::Logs(ticket, request, reply) => {
                dispatch_reply(auth, ticket, reply, |ctx| state.read_logs(ctx, request))
            }
            Self::Job(ticket, job, reply) => dispatch_reply(auth, ticket, reply, |ctx| {
                state.core.job(ctx, &job).map_err(Into::into)
            }),
            Self::Cancel(ticket, job, reply) => dispatch_reply(auth, ticket, reply, |ctx| {
                state.core.cancel_read(ctx, &job).map_err(Into::into)
            }),
        }
    }

    /// A worker without a configured authenticator must reject, never fall back
    /// to caller-provided identity or drop a reply as an uncertain side effect.
    pub(super) fn reject(self, error: WorkerError) {
        match self {
            Self::DebugStatus(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Exchange(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::List(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Get(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Acquire(_, _, reply) | Self::Renew(_, _, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Release(_, _, reply) | Self::Cancel(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Read(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Logs(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Job(_, _, reply) => {
                let _ = reply.send(Err(error));
            }
        }
    }
}

fn dispatch_reply<T>(
    auth: &Authenticator,
    ticket: AuthTicket,
    reply: Reply<T>,
    operation: impl FnOnce(&AccessContext) -> Result<T, WorkerError>,
) {
    let result = auth
        .dispatch(&ticket, operation)
        .map_err(auth_error)
        .and_then(|result| result);
    let _ = reply.send(result);
}

fn auth_error(error: AuthError) -> WorkerError {
    WorkerError::Core(match error {
        AuthError::Unauthorized => JournalError::Domain(ErrorCode::Unauthorized),
        AuthError::Unavailable => JournalError::Unavailable,
    })
}
