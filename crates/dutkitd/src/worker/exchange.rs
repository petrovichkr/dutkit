//! Bounded worker-owned asynchronous execution of explicitly enabled mock jobs.
use super::{WorkerError, dispatch::State};
use crate::auth::{AuthTicket, Authenticator};
use dutkit_core::{
    clock::Clock,
    gateway::{AccessContext, ExchangeGrant, ExchangeSpec},
    policy::Role,
    storage::{Completion, JobRecord, JobState, JournalError},
};
use dutkit_protocol::{ErrorCode, Id, TestExchangeRequest};

pub(super) struct PendingExchange {
    pub ticket: AuthTicket,
    pub job: JobRecord,
}

impl<C: Clock> State<C> {
    pub(super) fn queue_exchange(
        &mut self,
        context: &AccessContext,
        request: TestExchangeRequest,
    ) -> Result<ExchangeGrant, WorkerError> {
        // Reserve bounded local execution capacity BEFORE durable creation.
        let full = self.pending_exchanges.len() >= self.pending_capacity;
        let pending_key = full
            && self.pending_exchanges.iter().any(|pending| {
                self.core
                    .exchange_spec(context, &pending.job.id)
                    .is_ok_and(|spec| spec.idempotency_key == request.idempotency_key)
            });
        if full && !pending_key {
            return Err(JournalError::Domain(ErrorCode::RateLimited).into());
        }
        let entry = match self.entries.get(request.device_id.as_str()) {
            Some(entry) => entry,
            None => {
                self.core.get_device(context, &request.device_id)?;
                return Err(JournalError::Domain(ErrorCode::DeviceOffline).into());
            }
        };
        if !entry.test_profiles.contains(&request.test_profile_id) {
            return Err(JournalError::Domain(ErrorCode::InvalidArgument).into());
        }
        self.refresh()?;
        let spec = ExchangeSpec {
            device_id: request.device_id,
            lease_id: request.lease_id,
            test_profile_id: request.test_profile_id,
            timeout_ms: request.timeout_ms.get(),
            idempotency_key: request.idempotency_key,
        };
        Ok(self.core.queue_exchange(context, &spec)?)
    }

    fn execute_exchange(
        &mut self,
        context: &AccessContext,
        job: &JobRecord,
    ) -> Result<(), WorkerError> {
        if self.core.job(context, &job.id)?.state == JobState::Canceled {
            return Ok(());
        }
        self.refresh()?;
        let spec = self.core.exchange_spec(context, &job.id)?;
        let enabled = self
            .entries
            .get(spec.device_id.as_str())
            .is_some_and(|entry| entry.test_profiles.contains(&spec.test_profile_id));
        if !enabled {
            return Err(JournalError::Domain(ErrorCode::InvalidArgument).into());
        }
        self.core.start_exchange(context, &job.id)?;
        #[cfg(test)]
        self.at(super::dispatch::Stage::ExchangeStarted);
        self.refresh()?;
        #[cfg(test)]
        let performed_hook = if self
            .hook
            .as_ref()
            .is_some_and(|hook| hook.stage() == super::dispatch::Stage::ExchangePerformed)
        {
            self.hook.take()
        } else {
            None
        };
        let entry = self
            .entries
            .get_mut(spec.device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
        let adapter = entry
            .adapter
            .as_mut()
            .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
        self.core.dispatch_exchange(context, &job.id, || {
            let completion = match adapter.fixed_loopback_exchange(
                &entry.identity,
                spec.test_profile_id.as_str(),
                spec.timeout_ms,
            ) {
                Ok(()) => Completion::SafeSuccess,
                Err(ErrorCode::OutcomeUnknown | ErrorCode::IdentityChanged) => {
                    Completion::Uncertain
                }
                // This immediate synthetic loopback has no detached activity;
                // timeout is known stopped, never a statement about real UART.
                Err(_) => Completion::SafeFailure,
            };
            #[cfg(test)]
            if let Some(hook) = performed_hook {
                match hook {
                    super::dispatch::TestHook::Crash { entered, .. } => {
                        let _ = entered.send(adapter.exchange_attempts());
                        panic!("simulated exchange worker loss after I/O");
                    }
                    super::dispatch::TestHook::Pause {
                        entered, resume, ..
                    } => {
                        let _ = entered.send(adapter.exchange_attempts());
                        resume.recv().expect("test hook resumed");
                    }
                    _ => panic!("unsupported exchange-performed test hook"),
                }
            }
            completion
        })?;
        Ok(())
    }

    pub(super) fn run_pending_exchange(&mut self, auth: Option<&Authenticator>) {
        let Some(pending) = self.pending_exchanges.pop_front() else {
            return;
        };
        let result = self
            .refresh_file_credentials()
            .map_err(|_| ())
            .and_then(|_| {
                auth.ok_or(()).and_then(|auth| {
                    auth.dispatch(&pending.ticket, |ctx| {
                        self.execute_exchange(ctx, &pending.job)
                    })
                    .map_err(|_| ())
                })
            })
            .and_then(|result| result.map_err(|_| ()));
        if result.is_err() {
            // Cleanup authority is derived ONLY from the already durable job;
            // it may cancel queued work, never authorize or dispatch hardware.
            let cleanup = AccessContext::new(
                pending.job.owner_id.clone(),
                Role::Observer,
                Id::try_from("exchange-cleanup".to_owned()).expect("fixed ID"),
            );
            match self.core.job(&cleanup, &pending.job.id) {
                Ok(job) if job.state == JobState::Queued => {
                    if self.core.cancel_exchange(&cleanup, &job.id).is_err() {
                        panic!("exchange queued settlement failed; restart recovery required");
                    }
                }
                Ok(job)
                    if matches!(
                        job.state,
                        JobState::Canceled
                            | JobState::Failed
                            | JobState::Succeeded
                            | JobState::OutcomeUnknown
                    ) => {}
                // Never declare a running/possibly dispatched operation safely
                // stopped. Unwind drops SQLite; startup recovery makes it unknown
                // and keeps its group blocked. No automatic replay/restart.
                _ => panic!("exchange settlement uncertain; restart recovery required"),
            }
        }
    }
}
