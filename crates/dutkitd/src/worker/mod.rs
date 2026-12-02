//! Mock-only serialized blocking worker. Future handlers receive only
//! AuthenticatedClient, never MockClient, MockControl or raw core/SQLite/adapter.

mod authenticated;
mod dispatch;
mod reconciliation;
mod types;
pub use authenticated::AuthenticatedClient;
pub use types::{FixtureRead, FixtureReadRequest, MockDevice, WorkerError, WorkerReport};

use crate::auth::{Authenticator, Credential};
use dispatch::State;
use dutkit_core::{
    clock::Clock,
    gateway::{AccessContext, DeviceView, LeaseGrant},
    resources::DeviceCatalog,
    storage::{BlockRecord, JobRecord, JournalContext, JournalError, ReconciliationPlan},
};
use dutkit_hardware::MockFault;
use dutkit_protocol::{AcquireRequest, DeviceKind, ErrorCode, Id, TtlSeconds};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::{mpsc, oneshot};

type Reply<T> = oneshot::Sender<Result<T, WorkerError>>;
enum Command {
    Authenticated(authenticated::AuthCommand),
    List(AccessContext, Option<DeviceKind>, Reply<Vec<DeviceView>>),
    Get(AccessContext, Id, Reply<DeviceView>),
    Acquire(AccessContext, AcquireRequest, Reply<LeaseGrant>),
    Renew(AccessContext, Id, TtlSeconds, Reply<LeaseGrant>),
    Release(AccessContext, Id, Reply<()>),
    Read(AccessContext, FixtureReadRequest, Reply<FixtureRead>),
    Job(AccessContext, Id, Reply<JobRecord>),
    Cancel(AccessContext, Id, Reply<()>),
    Identity(Id, String, Reply<()>),
    Fault(Id, Option<MockFault>, Reply<()>),
    Attempts(Id, Reply<u64>),
    Blocked(Id, Reply<Option<BlockRecord>>),
    PrepareReconciliation(Id, Reply<ReconciliationPlan>),
    ConfirmReconciliation(ReconciliationPlan, JournalContext, Reply<BlockRecord>),
    Stop,
    #[cfg(test)]
    Hook(dispatch::TestHook, Reply<()>),
}

#[derive(Clone)]
struct Endpoint {
    sender: mpsc::Sender<Command>,
    stopping: Arc<AtomicBool>,
}

impl Endpoint {
    fn submit<T>(
        &self,
        build: impl FnOnce(Reply<T>) -> Command,
    ) -> Result<oneshot::Receiver<Result<T, WorkerError>>, WorkerError> {
        if self.stopping.load(Ordering::Acquire) {
            return Err(WorkerError::Closed);
        }
        let (reply, receive) = oneshot::channel();
        self.sender
            .try_send(build(reply))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => {
                    WorkerError::Core(JournalError::Domain(ErrorCode::RateLimited))
                }
                mpsc::error::TrySendError::Closed(_) => WorkerError::Closed,
            })?;
        Ok(receive)
    }

    async fn call<T>(&self, build: impl FnOnce(Reply<T>) -> Command) -> Result<T, WorkerError> {
        self.submit(build)?
            .await
            .map_err(|_| WorkerError::OutcomeUnknown)?
    }

    fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        // A full queue already wakes the worker; it checks stopping before each
        // command, closes admission and drains all commands previously admitted.
        let _ = self.sender.try_send(Command::Stop);
    }
}

/// Trusted local/test surface accepting asserted contexts. Never give this to
/// transport handlers; use AuthenticatedClient instead.
#[derive(Clone)]
pub struct MockClient {
    endpoint: Endpoint,
}

/// Read-only binding surface for trusted authentication middleware. It cannot
/// issue credentials, assert principals/roles, or access local mock controls.
#[derive(Clone)]
pub struct ClientFactory {
    endpoint: Endpoint,
    auth: Authenticator,
}

impl ClientFactory {
    pub fn bind(&self, credential: Credential) -> Result<AuthenticatedClient, WorkerError> {
        AuthenticatedClient::new(self.endpoint.clone(), self.auth.clone(), credential)
    }
}

impl MockClient {
    pub async fn list_devices(
        &self,
        context: AccessContext,
        kind: Option<DeviceKind>,
    ) -> Result<Vec<DeviceView>, WorkerError> {
        self.endpoint
            .call(|reply| Command::List(context, kind, reply))
            .await
    }

    pub async fn get_device(
        &self,
        context: AccessContext,
        device_id: Id,
    ) -> Result<DeviceView, WorkerError> {
        self.endpoint
            .call(|reply| Command::Get(context, device_id, reply))
            .await
    }

    pub async fn acquire(
        &self,
        context: AccessContext,
        request: AcquireRequest,
    ) -> Result<LeaseGrant, WorkerError> {
        self.endpoint
            .call(|reply| Command::Acquire(context, request, reply))
            .await
    }
    pub async fn renew(
        &self,
        context: AccessContext,
        lease_id: Id,
        ttl: TtlSeconds,
    ) -> Result<LeaseGrant, WorkerError> {
        self.endpoint
            .call(|reply| Command::Renew(context, lease_id, ttl, reply))
            .await
    }
    pub async fn release(&self, context: AccessContext, lease_id: Id) -> Result<(), WorkerError> {
        self.endpoint
            .call(|reply| Command::Release(context, lease_id, reply))
            .await
    }
    /// Admission is bounded and nonblocking. Dropping this receiver does not
    /// cancel/stop/replay the admitted operation; the worker must still settle it.
    pub fn submit_read(
        &self,
        context: AccessContext,
        request: FixtureReadRequest,
    ) -> Result<PendingRead, WorkerError> {
        Ok(PendingRead {
            reply: self
                .endpoint
                .submit(|reply| Command::Read(context, request, reply))?,
        })
    }
    pub async fn read(
        &self,
        context: AccessContext,
        request: FixtureReadRequest,
    ) -> Result<FixtureRead, WorkerError> {
        self.submit_read(context, request)?.receive().await
    }
    pub async fn job(&self, context: AccessContext, job_id: Id) -> Result<JobRecord, WorkerError> {
        self.endpoint
            .call(|reply| Command::Job(context, job_id, reply))
            .await
    }
    pub async fn cancel(&self, context: AccessContext, job_id: Id) -> Result<(), WorkerError> {
        self.endpoint
            .call(|reply| Command::Cancel(context, job_id, reply))
            .await
    }
}

pub struct PendingRead {
    reply: oneshot::Receiver<Result<FixtureRead, WorkerError>>,
}
impl PendingRead {
    pub async fn receive(self) -> Result<FixtureRead, WorkerError> {
        self.reply.await.map_err(|_| WorkerError::OutcomeUnknown)?
    }
}

/// Local daemon/test orchestration, NOT an operator socket or remote control API.
#[derive(Clone)]
pub struct MockControl {
    endpoint: Endpoint,
}
impl MockControl {
    pub async fn set_identity(&self, device_id: Id, identity: String) -> Result<(), WorkerError> {
        self.endpoint
            .call(|reply| Command::Identity(device_id, identity, reply))
            .await
    }
    pub async fn set_fault(
        &self,
        device_id: Id,
        fault: Option<MockFault>,
    ) -> Result<(), WorkerError> {
        self.endpoint
            .call(|reply| Command::Fault(device_id, fault, reply))
            .await
    }
    pub async fn attempts(&self, device_id: Id) -> Result<u64, WorkerError> {
        self.endpoint
            .call(|reply| Command::Attempts(device_id, reply))
            .await
    }
    pub async fn blocked_group(&self, group_id: Id) -> Result<Option<BlockRecord>, WorkerError> {
        self.endpoint
            .call(|reply| Command::Blocked(group_id, reply))
            .await
    }
    #[cfg(test)]
    async fn install_hook(&self, hook: dispatch::TestHook) -> Result<(), WorkerError> {
        self.endpoint.call(|reply| Command::Hook(hook, reply)).await
    }
}

pub struct MockWorker {
    endpoint: Endpoint,
    auth: Option<Authenticator>,
    finished: Option<oneshot::Receiver<WorkerReport>>,
}

impl MockWorker {
    /// Start a dedicated OS thread. SQLite open/recovery and all adapter access
    /// happen there, never on a Tokio executor. No listening socket is opened.
    pub async fn start<C: Clock + Send + 'static>(
        path: PathBuf,
        catalog: DeviceCatalog,
        clock: C,
        devices: Vec<MockDevice>,
        capacity: usize,
    ) -> Result<Self, WorkerError> {
        Self::start_inner(path, catalog, clock, devices, capacity, None).await
    }

    pub async fn start_authenticated<C: Clock + Send + 'static>(
        path: PathBuf,
        catalog: DeviceCatalog,
        clock: C,
        devices: Vec<MockDevice>,
        capacity: usize,
        auth: Authenticator,
    ) -> Result<Self, WorkerError> {
        Self::start_inner(path, catalog, clock, devices, capacity, Some(auth)).await
    }

    async fn start_inner<C: Clock + Send + 'static>(
        path: PathBuf,
        catalog: DeviceCatalog,
        clock: C,
        devices: Vec<MockDevice>,
        capacity: usize,
        auth: Option<Authenticator>,
    ) -> Result<Self, WorkerError> {
        if !(1..=64).contains(&capacity) {
            return Err(WorkerError::Core(JournalError::Domain(
                ErrorCode::InvalidArgument,
            )));
        }
        let entries = dispatch::validate_devices(&catalog, devices)?;
        let (sender, receiver) = mpsc::channel(capacity);
        let stopping = Arc::new(AtomicBool::new(false));
        let endpoint = Endpoint {
            sender,
            stopping: stopping.clone(),
        };
        let (ready, ready_rx) = oneshot::channel();
        let (finished, finished_rx) = oneshot::channel();
        let thread_auth = auth.clone();
        let thread = std::thread::Builder::new()
            .name("dutkit-mock-worker".into())
            .spawn(move || {
                match State::open(path, catalog, clock, entries) {
                    Ok(state) => {
                        if ready.send(Ok(())).is_ok() {
                            // The completion sender must outlive ALL state, including
                            // on unwind. Otherwise a lost-worker reply can race SQLite
                            // teardown and a restart sees a still-owned database.
                            // Never reuse poisoned state or replay an operation.
                            let stop = stopping.clone();
                            let outcome =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    run(state, receiver, stop, thread_auth)
                                }));
                            stopping.store(true, Ordering::Release);
                            if let Ok(report) = outcome {
                                let _ = finished.send(report);
                            }
                        }
                    }
                    Err(error) => {
                        let _ = ready.send(Err(error));
                    }
                }
            })
            .map_err(|_| WorkerError::Closed)?;
        // Completion is acknowledged only AFTER the state/DB have been dropped.
        // Detach rather than performing a blocking thread join on an async caller.
        drop(thread);
        ready_rx.await.map_err(|_| WorkerError::OutcomeUnknown)??;
        Ok(Self {
            endpoint,
            auth,
            finished: Some(finished_rx),
        })
    }

    pub fn authenticated_client(
        &self,
        credential: Credential,
    ) -> Result<AuthenticatedClient, WorkerError> {
        let auth = self
            .auth
            .as_ref()
            .ok_or(WorkerError::Core(JournalError::Unavailable))?;
        AuthenticatedClient::new(self.endpoint.clone(), auth.clone(), credential)
    }

    pub fn client_factory(&self) -> Result<ClientFactory, WorkerError> {
        let auth = self
            .auth
            .as_ref()
            .ok_or(WorkerError::Core(JournalError::Unavailable))?;
        Ok(ClientFactory {
            endpoint: self.endpoint.clone(),
            auth: auth.clone(),
        })
    }

    pub fn client(&self) -> MockClient {
        MockClient {
            endpoint: self.endpoint.clone(),
        }
    }
    pub fn control(&self) -> MockControl {
        MockControl {
            endpoint: self.endpoint.clone(),
        }
    }

    pub async fn shutdown(mut self) -> Result<WorkerReport, WorkerError> {
        self.endpoint.stop();
        self.finished
            .take()
            .ok_or(WorkerError::Closed)?
            .await
            .map_err(|_| WorkerError::OutcomeUnknown)
    }
}

impl Drop for MockWorker {
    fn drop(&mut self) {
        self.endpoint.stop();
    }
}

fn run<C: Clock>(
    mut state: State<C>,
    mut receiver: mpsc::Receiver<Command>,
    stopping: Arc<AtomicBool>,
    auth: Option<Authenticator>,
) -> WorkerReport {
    let mut processed_commands = 0u64;
    while let Some(command) = receiver.blocking_recv() {
        if stopping.load(Ordering::Acquire) {
            receiver.close();
        }
        processed_commands = processed_commands.saturating_add(1);
        match command {
            Command::Authenticated(command) => match auth.as_ref() {
                Some(auth) => command.run(&mut state, auth),
                None => command.reject(WorkerError::Core(JournalError::Unavailable)),
            },
            Command::List(ctx, kind, reply) => {
                let _ = reply.send(state.core.list_devices(&ctx, kind).map_err(Into::into));
            }
            Command::Get(ctx, device, reply) => {
                let _ = reply.send(state.core.get_device(&ctx, &device).map_err(Into::into));
            }
            Command::Acquire(ctx, request, reply) => {
                let _ = reply.send(state.core.acquire(&ctx, &request).map_err(Into::into));
            }
            Command::Renew(ctx, lease, ttl, reply) => {
                let _ = reply.send(state.core.renew(&ctx, &lease, ttl).map_err(Into::into));
            }
            Command::Release(ctx, lease, reply) => {
                let _ = reply.send(state.core.release(&ctx, &lease).map_err(Into::into));
            }
            Command::Read(ctx, request, reply) => {
                let _ = reply.send(state.read(&ctx, request));
            }
            Command::Job(ctx, job, reply) => {
                let _ = reply.send(state.core.job(&ctx, &job).map_err(Into::into));
            }
            Command::Cancel(ctx, job, reply) => {
                let _ = reply.send(state.core.cancel_read(&ctx, &job).map_err(Into::into));
            }
            Command::Identity(device, identity, reply) => {
                let _ = reply.send(state.set_identity(&device, identity));
            }
            Command::Fault(device, fault, reply) => {
                let _ = reply.send(state.set_fault(&device, fault));
            }
            Command::Attempts(device, reply) => {
                let _ = reply.send(state.attempts(&device));
            }
            Command::Blocked(group, reply) => {
                let _ = reply.send(state.core.blocked_group(group.as_str()).map_err(Into::into));
            }
            Command::PrepareReconciliation(group, reply) => {
                let _ = reply.send(state.prepare_reconciliation(&group));
            }
            Command::ConfirmReconciliation(plan, context, reply) => {
                let _ = reply.send(state.confirm_reconciliation(plan, context));
            }
            Command::Stop => receiver.close(),
            #[cfg(test)]
            Command::Hook(hook, reply) => {
                state.hook = Some(hook);
                let _ = reply.send(Ok(()));
            }
        }
    }
    let report = state.report(processed_commands);
    drop(state); // release runtime SQLite ownership before notifying the caller
    stopping.store(true, Ordering::Release);
    report
}

#[cfg(test)]
mod tests;
