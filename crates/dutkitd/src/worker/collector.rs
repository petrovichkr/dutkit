//! Fixed synthetic UART collection. No device I/O, adapter thread, job, replay
//! queue, or retained source bytes. Driven only by serialized worker timer turns.
use super::{WorkerError, dispatch::State};
use crate::auth::{AuthTicket, Authenticator};
use dutkit_core::{clock::Clock, gateway::AccessContext, storage::JournalError};
use dutkit_protocol::{ErrorCode, Id, ReadLimit};
use std::time::{Duration, Instant};

pub(super) const PERIOD: Duration = Duration::from_millis(100);
const TICK: [u8; 4] = [0, 255, b'T', b'\n'];

#[derive(Clone)]
pub(super) enum Authority {
    Authenticated(AuthTicket),
    TrustedLocal(std::sync::Arc<AccessContext>),
}

pub(super) struct Collector {
    lease: Id,
    authority: Authority,
    next: Instant,
}

impl Collector {
    pub(super) fn new(lease: Id, authority: Authority) -> Self {
        Self {
            lease,
            authority,
            next: Instant::now() + PERIOD,
        }
    }
}

impl<C: Clock> State<C> {
    pub(super) fn next_collection_deadline(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter_map(|e| e.collector.as_ref().map(|c| c.next))
            .min()
    }

    pub(super) fn stop_collectors(&mut self) {
        for entry in self.entries.values_mut() {
            if entry.log_source.is_some() {
                entry.collector = None;
                // Shutdown closes admission but drains accepted log reads.
                // Keep retention until validation purges it or State drops.
            }
        }
    }

    /// At most ONE append per turn. Schedule from now, never from the missed
    /// deadline: stalls cannot cause catch-up bursts or replay old source bytes.
    pub(super) fn collect_due(&mut self, auth: Option<&Authenticator>, now: Instant) {
        let Some(device) = self
            .entries
            .iter()
            .filter_map(|(id, e)| e.collector.as_ref().map(|c| (id, c.next)))
            .filter(|(_, deadline)| *deadline <= now)
            .min_by_key(|(_, deadline)| *deadline)
            .map(|(id, _)| id.clone())
        else {
            return;
        };
        let mut collector = self
            .entries
            .get_mut(&device)
            .expect("selected entry")
            .collector
            .take()
            .expect("selected collector");
        let result = match &collector.authority {
            Authority::Authenticated(ticket) => match self
                .refresh_file_credentials()
                .and_then(|_| auth.ok_or(WorkerError::Core(JournalError::Unavailable)))
            {
                Ok(auth) => auth
                    .dispatch(ticket, |ctx| {
                        self.append_tick(&device, &collector.lease, ctx)
                    })
                    .map_err(|_| WorkerError::Core(JournalError::Unavailable))
                    .and_then(|r| r),
                Err(error) => Err(error),
            },
            Authority::TrustedLocal(context) => {
                self.append_tick(&device, &collector.lease, context)
            }
        };
        let entry = self.entries.get_mut(&device).expect("selected entry");
        match result {
            Ok(()) => {
                // Include time spent in the synchronous turn in the delay.
                collector.next = now.max(Instant::now()) + PERIOD;
                entry.collector = Some(collector);
            }
            Err(_) => {
                // Every denial is terminal for this acquisition, including
                // unavailable/poisoned clocks/journal/auth. Never queue for a
                // successor, renew, restored identity or reactivated credential.
                entry.history = None;
            }
        }
    }

    fn append_tick(
        &mut self,
        device: &str,
        lease: &Id,
        context: &AccessContext,
    ) -> Result<(), WorkerError> {
        self.refresh()?;
        self.purge_logs()?;
        let entry = self
            .entries
            .get_mut(device)
            .ok_or(JournalError::Unavailable)?;
        if !entry.collection_healthy() {
            return Err(JournalError::Domain(ErrorCode::DeviceOffline).into());
        }
        self.core.with_log_access(
            context,
            device,
            lease,
            ReadLimit::try_from(1).expect("fixed limit"),
            || {
                let history = entry
                    .history
                    .as_mut()
                    .filter(|h| &h.lease == lease)
                    .ok_or(JournalError::Domain(ErrorCode::InvalidArgument))?;
                history
                    .ring
                    .append(&TICK)
                    .map_err(|_| JournalError::Unavailable)?;
                entry.collection_attempts = entry.collection_attempts.saturating_add(1);
                Ok::<_, WorkerError>(())
            },
        )?
    }
}

#[cfg(all(test, target_os = "linux"))]
mod file_tests;
#[cfg(test)]
mod tests;
