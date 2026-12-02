//! Software-only, lease-private log retention. No hardware jobs or I/O.
use super::{WorkerError, dispatch::State};
use dutkit_core::{
    clock::Clock,
    gateway::{AccessContext, LeaseGrant},
    storage::JournalError,
};
use dutkit_hardware::buffer::ByteRing;
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, ReadLimit, ReadLogsOutput, ReadLogsRequest};

pub(super) const RETENTION: usize = 8192;

pub(super) struct History {
    pub(super) lease: Id,
    scope: String,
    pub(super) ring: ByteRing,
}

fn invalid() -> WorkerError {
    JournalError::Domain(ErrorCode::InvalidArgument).into()
}

impl History {
    fn new(lease: Id) -> Result<Self, WorkerError> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(|_| WorkerError::Core(JournalError::Unavailable))?;
        let scope = random.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Self {
            lease,
            scope,
            ring: ByteRing::new(RETENTION).map_err(|_| invalid())?,
        })
    }

    fn read(&self, request: &ReadLogsRequest) -> Result<ReadLogsOutput, WorkerError> {
        if self.lease != request.lease_id {
            return Err(invalid());
        }
        let position = match &request.cursor {
            None => 0,
            Some(cursor) => {
                let text = cursor.as_str();
                if text.len() != 49
                    || text.get(..32) != Some(self.scope.as_str())
                    || text.as_bytes()[32] != b'-'
                    || !text[33..]
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return Err(invalid());
                }
                u64::from_str_radix(&text[33..], 16).map_err(|_| invalid())?
            }
        };
        let chunk = self
            .ring
            .read_position(position, request.limit_bytes)
            .map_err(|_| invalid())?;
        Ok(ReadLogsOutput {
            device_id: request.device_id.clone(),
            lease_id: self.lease.clone(),
            data_base64: base64(&chunk.bytes),
            next_cursor: Id::try_from(format!(
                "{}-{:016x}",
                self.scope,
                chunk.next_cursor.position()
            ))
            .map_err(|_| invalid())?,
            truncated: chunk.truncated,
            untrusted: true,
        })
    }
}

impl<C: Clock> State<C> {
    pub(super) fn release_logs(
        &mut self,
        context: &AccessContext,
        lease: &Id,
    ) -> Result<(), WorkerError> {
        self.core.release(context, lease)?;
        self.purge_logs()
    }
    /// Maintenance occurs in serialized worker turns, including collector turns.
    pub(super) fn purge_logs(&mut self) -> Result<(), WorkerError> {
        let active = self.core.active_log_leases()?;
        for entry in self.entries.values_mut() {
            if entry
                .history
                .as_ref()
                .is_some_and(|h| !active.contains(&h.lease))
            {
                entry.history = None;
                entry.collector = None;
            }
        }
        Ok(())
    }

    pub(super) fn acquire_logs(
        &mut self,
        context: &AccessContext,
        request: AcquireRequest,
        authority: super::collector::Authority,
    ) -> Result<LeaseGrant, WorkerError> {
        self.refresh()?;
        let grant = self.core.acquire(context, &request)?;
        self.purge_logs()?;
        // Synthesize the explicit startup fixture once at first acquisition,
        // never on cursor reads or subsequent leases.
        for member in &grant.members {
            let Some(entry) = self.entries.get_mut(member.device_id.as_str()) else {
                continue;
            };
            if !entry.log_enabled {
                continue;
            }
            let history = History::new(grant.lease_id.clone())?;
            self.core.with_log_access(
                context,
                member.device_id.as_str(),
                &grant.lease_id,
                ReadLimit::try_from(1).map_err(|_| invalid())?,
                || {
                    entry.history = Some(history);
                    entry.collector = entry.log_source.map(|_| {
                        super::collector::Collector::new(grant.lease_id.clone(), authority.clone())
                    });
                    if let Some(fixture) = entry.log_fixture.take() {
                        entry
                            .history
                            .as_mut()
                            .expect("history installed")
                            .ring
                            .append(&fixture)
                            .map_err(|_| invalid())?;
                    }
                    Ok::<_, WorkerError>(())
                },
            )??;
        }
        Ok(grant)
    }

    /// Trusted local injection only: rejected bytes are discarded, not queued
    /// for the next lease. Validation precedes every append side effect.
    pub(super) fn feed_logs(
        &mut self,
        context: &AccessContext,
        request: ReadLogsRequest,
        bytes: Vec<u8>,
    ) -> Result<(), WorkerError> {
        if bytes.len() > RETENTION {
            return Err(invalid());
        }
        self.refresh()?;
        self.purge_logs()?;
        let entry = self
            .entries
            .get_mut(request.device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
        self.core.with_log_access(
            context,
            request.device_id.as_str(),
            &request.lease_id,
            request.limit_bytes,
            || {
                let history = entry
                    .history
                    .as_mut()
                    .filter(|h| h.lease == request.lease_id)
                    .ok_or_else(invalid)?;
                history.ring.append(&bytes).map_err(|_| invalid())
            },
        )?
    }

    pub(super) fn read_logs(
        &mut self,
        context: &AccessContext,
        request: ReadLogsRequest,
    ) -> Result<ReadLogsOutput, WorkerError> {
        self.refresh()?;
        self.purge_logs()?;
        self.core.validate_read_request(
            context,
            request.device_id.as_str(),
            request.limit_bytes,
        )?;
        let entry = self
            .entries
            .get(request.device_id.as_str())
            .ok_or(JournalError::Domain(ErrorCode::DeviceOffline))?;
        self.core.with_log_access(
            context,
            request.device_id.as_str(),
            &request.lease_id,
            request.limit_bytes,
            || entry.history.as_ref().ok_or_else(invalid)?.read(&request),
        )?
    }
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        output.push(TABLE[(a >> 2) as usize] as char);
        output.push(TABLE[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        output.push(if chunk.len() > 1 {
            TABLE[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        output.push(if chunk.len() > 2 {
            TABLE[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_binary_base64() {
        for (bytes, encoded) in [
            (b"".as_slice(), ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (&[0, 255, 0xe2, 0x82, 0xac], "AP/igqw="),
        ] {
            assert_eq!(base64(bytes), encoded);
        }
    }
}
