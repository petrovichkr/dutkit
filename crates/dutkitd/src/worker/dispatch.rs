use super::{FixtureRead, FixtureReadRequest, MockDevice, WorkerError, WorkerReport};
use dutkit_core::{
    clock::Clock,
    config::DeviceConfig,
    gateway::{AccessContext, GatewayCore},
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
    storage::{Completion, JobState, JournalError},
};
use dutkit_hardware::{Adapter, MockAdapter, MockFault};
use dutkit_protocol::{ErrorCode, Id};
use std::{collections::BTreeMap, path::PathBuf};

pub(super) struct Entry {
    pub(super) debug_probe: bool,
    pub(super) debug_service: Option<super::MockDebugService>,
    pub(super) debug_service_identity: Option<String>,
    pub(super) identity: String,
    pub(super) test_profiles: Vec<Id>,
    observed_identity: String,
    pub(super) adapter: Option<MockAdapter>,
    pub(super) log_fixture: Option<Vec<u8>>,
    pub(super) log_enabled: bool,
    pub(super) history: Option<super::logs::History>,
    pub(super) log_source: Option<super::MockLogSource>,
    pub(super) collector: Option<super::collector::Collector>,
    pub(super) collection_attempts: u64,
    fault: Option<MockFault>,
    fixture_len: usize,
}

impl Entry {
    pub(super) fn collection_healthy(&self) -> bool {
        self.fault.is_none() && matches!(self.observation(), Ok(ObservationState::Ready { .. }))
    }
    fn observation(&self) -> Result<ObservationState, WorkerError> {
        let actual = self
            .adapter
            .as_ref()
            .map(MockAdapter::identity)
            .unwrap_or(&self.observed_identity);
        if self.fault == Some(MockFault::Offline) {
            return Ok(ObservationState::Offline);
        }
        if self.adapter.is_none() && self.fault.is_some() {
            return Ok(ObservationState::Faulted);
        }
        if actual != self.identity {
            return Ok(ObservationState::Faulted);
        }
        Ok(ObservationState::Ready {
            identity: DeviceIdentity::try_from(actual.to_owned()).map_err(JournalError::from)?,
        })
    }

    fn attempts(&self) -> u64 {
        self.adapter
            .as_ref()
            .map(MockAdapter::attempts)
            .unwrap_or(0)
    }
}

pub(super) fn validate_devices(
    catalog: &DeviceCatalog,
    devices: Vec<MockDevice>,
) -> Result<BTreeMap<String, Entry>, WorkerError> {
    let mut entries = BTreeMap::new();
    for device in devices {
        let definition = catalog
            .device(device.device_id.as_str())
            .map_err(JournalError::from)?;
        DeviceIdentity::try_from(device.identity.clone()).map_err(JournalError::from)?;
        let max_read = match definition.configuration() {
            DeviceConfig::Uart { max_read_bytes, .. } => Some(*max_read_bytes),
            _ => None,
        };
        if entries.contains_key(device.device_id.as_str())
            || (device.debug_service.is_some()
                && definition.kind() != dutkit_protocol::DeviceKind::DebugProbe)
            || device.fixture.len() > 1_048_576
            || (max_read.is_none() && !device.fixture.is_empty())
            || device.test_profiles.len() > 1
            || device
                .test_profiles
                .iter()
                .any(|id| id.as_str() != "mock-loopback-v1")
            || (max_read.is_none() && !device.test_profiles.is_empty())
            || (device.log_source.is_some()
                && (max_read.is_none()
                    || !definition
                        .capabilities()
                        .contains(&dutkit_protocol::Capability::ReadLogs)
                    || !device.fixture.is_empty()))
        {
            return Err(WorkerError::Core(JournalError::Domain(
                ErrorCode::InvalidArgument,
            )));
        }
        let fixture_len = device.fixture.len();
        let log_enabled = definition
            .capabilities()
            .contains(&dutkit_protocol::Capability::ReadLogs);
        let log_fixture = log_enabled.then(|| device.fixture.clone());
        let adapter = max_read.map(|_| MockAdapter::new(device.identity.clone(), device.fixture));
        entries.insert(
            device.device_id.as_str().to_owned(),
            Entry {
                debug_probe: definition.kind() == dutkit_protocol::DeviceKind::DebugProbe,
                debug_service: device.debug_service,
                debug_service_identity: Some(device.identity.clone()),
                observed_identity: device.identity.clone(),
                identity: device.identity,
                test_profiles: device.test_profiles,
                adapter,
                log_fixture,
                log_enabled,
                history: None,
                log_source: device.log_source,
                collector: None,
                collection_attempts: 0,
                fault: None,
                fixture_len,
            },
        );
    }
    Ok(entries)
}

pub(super) struct State<C: Clock> {
    pub core: GatewayCore<C>,
    pub(super) stand_members: Vec<(Id, Vec<Id>)>,
    pub(super) file_credentials: Option<std::sync::Arc<crate::auth_file::FileCredentialProvider>>,
    pub(super) entries: BTreeMap<String, Entry>,
    pub(super) pending_exchanges: std::collections::VecDeque<super::exchange::PendingExchange>,
    pub(super) pending_capacity: usize,
    pub(super) uart: super::uart::Streams,
    #[cfg(test)]
    pub hook: Option<TestHook>,
}

impl<C: Clock> State<C> {
    pub fn open(
        path: PathBuf,
        catalog: DeviceCatalog,
        clock: C,
        entries: BTreeMap<String, Entry>,
        capacity: usize,
    ) -> Result<Self, WorkerError> {
        let stand_members: Vec<_> = catalog
            .stands()
            .map(|stand| (stand.id().clone(), stand.members().to_vec()))
            .collect();
        let core = if stand_members.is_empty() {
            GatewayCore::open(&path, catalog, clock)?
        } else {
            GatewayCore::open_stand(&path, catalog, clock)?
        };
        let mut state = Self {
            core,
            stand_members,
            file_credentials: None,
            entries,
            pending_exchanges: std::collections::VecDeque::with_capacity(capacity),
            pending_capacity: capacity,
            uart: super::uart::Streams::default(),
            #[cfg(test)]
            hook: None,
        };
        state.refresh()?;
        Ok(state)
    }

    pub(super) fn refresh(&mut self) -> Result<(), WorkerError> {
        for (id, entry) in &self.entries {
            self.core.observe(id, entry.observation()?)?;
        }
        Ok(())
    }

    /// Blocking protected-file refresh on the sole OS worker thread. Call ONLY
    /// outside auth.dispatch: reconciliation/suspension may need its write lock.
    pub(super) fn refresh_file_credentials(&self) -> Result<(), WorkerError> {
        if let Some(provider) = &self.file_credentials {
            provider
                .reload()
                .map_err(|_| WorkerError::Core(JournalError::Unavailable))?;
        }
        Ok(())
    }

    pub fn attempts(&self, device_id: &Id) -> Result<u64, WorkerError> {
        Ok(self
            .entries
            .get(device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::NotFound))?
            .attempts())
    }

    pub(super) fn confirm_group_stopped(&mut self, members: &[Id]) -> Result<(), WorkerError> {
        for member in members {
            let entry = self
                .entries
                .get(member.as_str())
                .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
            if entry.fault.is_some() {
                return Err(JournalError::Domain(ErrorCode::OutcomeUnknown).into());
            }
            if !matches!(entry.observation()?, ObservationState::Ready { .. }) {
                return Err(JournalError::Domain(ErrorCode::DeviceOffline).into());
            }
            if let Some(adapter) = &entry.adapter {
                adapter
                    .confirm_stopped(&entry.identity)
                    .map_err(JournalError::from)?;
            }
        }
        Ok(())
    }

    pub fn set_identity(&mut self, device_id: &Id, identity: String) -> Result<(), WorkerError> {
        DeviceIdentity::try_from(identity.clone()).map_err(JournalError::from)?;
        let entry = self
            .entries
            .get_mut(device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::NotFound))?;
        if entry.identity != identity {
            // A later return to the same spelling must not revive stale service
            // evidence after an intervening replacement identity.
            entry.debug_service_identity = None;
        }
        entry.identity = identity.clone();
        entry.observed_identity = identity.clone();
        if let Some(adapter) = &mut entry.adapter {
            adapter.set_identity(identity);
        }
        self.refresh()
    }

    pub fn set_fault(
        &mut self,
        device_id: &Id,
        fault: Option<MockFault>,
    ) -> Result<(), WorkerError> {
        let entry = self
            .entries
            .get_mut(device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::NotFound))?;
        entry.fault = fault;
        if let Some(adapter) = &mut entry.adapter {
            adapter.set_fault(fault);
        }
        self.refresh()
    }

    fn settle_not_dispatched(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
        error: JournalError,
    ) -> WorkerError {
        // Only a known pre-dispatch domain rejection permits safe settlement.
        // A storage/clock error poisons core; preserve its unfinished evidence.
        if matches!(error, JournalError::Domain(_)) {
            let result = match self.core.job(context, job_id) {
                Ok(job) if job.state == JobState::Queued => self.core.cancel_read(context, job_id),
                Ok(job) if job.state == JobState::Running => {
                    self.core
                        .complete_read(context, job_id, Completion::SafeFailure)
                }
                Ok(_) | Err(JournalError::Domain(_)) => Ok(()),
                Err(_) => return WorkerError::OutcomeUnknown,
            };
            if result.is_err() {
                return WorkerError::OutcomeUnknown;
            }
        }
        WorkerError::Core(error)
    }

    pub fn read(
        &mut self,
        context: &AccessContext,
        request: FixtureReadRequest,
    ) -> Result<FixtureRead, WorkerError> {
        self.core
            .validate_read_request(context, request.device_id.as_str(), request.limit)?;
        let limit = request.limit.get() as u16; // ReadLimit is validated 1..=8192.
        if !self.entries.contains_key(request.device_id.as_str()) {
            return Err(WorkerError::Core(JournalError::Domain(
                ErrorCode::DeviceOffline,
            )));
        }
        self.refresh()?;
        let job = self
            .core
            .queue_read(context, request.device_id.as_str(), &request.lease_id)?;
        #[cfg(test)]
        self.at(Stage::Queued);
        if let Err(error) = self.core.start_read(context, &job.id) {
            return Err(self.settle_not_dispatched(context, &job.id, error));
        }
        #[cfg(test)]
        self.at(Stage::Started);
        // Inspect all explicit mock observations again. No command, await or
        // release/hotplug handler can interleave through the following dispatch.
        self.refresh()?;
        let entry = self
            .entries
            .get_mut(request.device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
        let adapter = entry
            .adapter
            .as_mut()
            .ok_or(JournalError::Domain(ErrorCode::Forbidden))?;
        let fixture_len = entry.fixture_len;
        let outcome = self
            .core
            .dispatch_read(context, &job.id, || adapter.read(&entry.identity, limit));
        let mut outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => return Err(self.settle_not_dispatched(context, &job.id, error)),
        };
        #[cfg(test)]
        self.at(Stage::Read);
        if matches!(&outcome, Ok(bytes) if bytes.len() > usize::from(limit)) {
            outcome = Err(ErrorCode::OutcomeUnknown);
        }
        let completion = match &outcome {
            Ok(_) => Completion::SafeSuccess,
            Err(ErrorCode::OutcomeUnknown | ErrorCode::IdentityChanged) => Completion::Uncertain,
            // This classification is valid ONLY for this immediate, in-memory
            // mock, which has no detached or pending I/O after returning.
            Err(_) => Completion::SafeFailure,
        };
        self.core
            .complete_read(context, &job.id, completion)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        let job = self
            .core
            .job(context, &job.id)
            .map_err(|_| WorkerError::OutcomeUnknown)?;
        #[cfg(test)]
        self.at(Stage::Committed);
        match outcome {
            Ok(bytes) => Ok(FixtureRead {
                truncated: fixture_len > bytes.len(),
                bytes,
                job,
            }),
            Err(code) => Err(WorkerError::ReadFailed {
                job_id: job.id,
                code,
            }),
        }
    }

    pub fn report(&self, processed_commands: u64) -> WorkerReport {
        WorkerReport {
            processed_commands,
            read_attempts: self
                .entries
                .iter()
                .map(|(id, entry)| (id.clone(), entry.attempts()))
                .collect(),
            exchange_attempts: self
                .entries
                .iter()
                .map(|(id, entry)| {
                    (
                        id.clone(),
                        entry
                            .adapter
                            .as_ref()
                            .map(MockAdapter::exchange_attempts)
                            .unwrap_or(0),
                    )
                })
                .collect(),
        }
    }

    #[cfg(test)]
    pub(super) fn at(&mut self, stage: Stage) {
        if self.hook.as_ref().is_some_and(|hook| hook.stage() == stage) {
            let attempts = self
                .entries
                .values()
                .fold(0u64, |sum, entry| sum.saturating_add(entry.attempts()));
            match self.hook.take().expect("test hook exists") {
                TestHook::Pause {
                    entered, resume, ..
                } => {
                    let _ = entered.send(attempts);
                    resume.recv().expect("test hook resumed");
                }
                TestHook::Crash { entered, .. } => {
                    let _ = entered.send(attempts);
                    panic!("simulated mock worker loss");
                }
                TestHook::IdentityDrift {
                    device, identity, ..
                } => {
                    self.entries
                        .get_mut(device.as_str())
                        .expect("test fixture exists")
                        .adapter
                        .as_mut()
                        .expect("test UART fixture")
                        .set_identity(identity);
                }
            }
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    ExchangeQueued,
    ExchangeStarted,
    ExchangePerformed,
    Queued,
    Started,
    Read,
    Committed,
}

#[cfg(test)]
pub(super) enum TestHook {
    Pause {
        stage: Stage,
        entered: tokio::sync::oneshot::Sender<u64>,
        resume: std::sync::mpsc::Receiver<()>,
    },
    Crash {
        stage: Stage,
        entered: tokio::sync::oneshot::Sender<u64>,
    },
    IdentityDrift {
        stage: Stage,
        device: Id,
        identity: String,
    },
}
#[cfg(test)]
impl TestHook {
    pub(super) fn stage(&self) -> Stage {
        match self {
            Self::Pause { stage, .. }
            | Self::Crash { stage, .. }
            | Self::IdentityDrift { stage, .. } => *stage,
        }
    }
}
