use super::{AccessContext, GatewayCore, commit_domain, require_ready, stand::read_owned};
use crate::{
    clock::Clock,
    storage::{JournalError, StandLease, read_id, stands},
};
use dutkit_protocol::{Capability, ErrorCode, Id};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
    time::Instant,
};

#[derive(Debug, Clone)]
struct RuntimeScope(Arc<()>);

impl PartialEq for RuntimeScope {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for RuntimeScope {}

impl Hash for RuntimeScope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

/// Opaque worker identity for one connection, including across reconnects.
/// This identifies a journal row; it does not authorize I/O by itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StandChannelPermit {
    scope: RuntimeScope,
    sequence: i64,
    epoch: u64,
    lease_id: Id,
    device_id: Id,
}

impl StandChannelPermit {
    pub fn lease_id(&self) -> &Id {
        &self.lease_id
    }

    pub fn device_id(&self) -> &Id {
        &self.device_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandChannelCandidate {
    pub permit: StandChannelPermit,
    /// Otherwise the worker must still revalidate the bound credential.
    pub stop_required: bool,
}

impl<C: Clock> GatewayCore<C> {
    /// Durably register opening before touching the adapter. The serialized
    /// worker must authorize again immediately before adapter access.
    pub fn stand_channel_opening(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
        device_id: &Id,
    ) -> Result<StandChannelPermit, JournalError> {
        self.require_stand_mode(true)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                let lease = read_owned(&tx, &self.journal.catalog, context, lease_id, now)?;
                if lease.deadline.as_nanos() <= now as u128 {
                    stands::revoke(&tx, self.journal.epoch, None, lease_id, "expired", started)?;
                }
                check_channel_access(
                    &tx,
                    self.journal.epoch,
                    &self.observations,
                    &lease,
                    device_id,
                )?;
                let group = self.journal.catalog.device(device_id.as_str())?.group_id();
                let busy: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM stand_channels WHERE group_id = ?1 AND state <> 'stopped')
                         OR EXISTS (SELECT 1 FROM jobs WHERE group_id = ?1 AND state IN ('queued', 'running'))",
                    [group.as_str()],
                    |row| row.get(0),
                )?;
                if busy {
                    return Err(ErrorCode::Busy.into());
                }
                let sequence = tx.query_row(
                    "INSERT INTO stand_channels (lease_id, device_id, group_id, state)
                     VALUES (?1, ?2, ?3, 'opening') RETURNING sequence",
                    params![lease_id.as_str(), device_id.as_str(), group.as_str()],
                    |row| row.get(0),
                )?;
                Ok(StandChannelPermit {
                    scope: RuntimeScope(self.journal.runtime_scope.clone()),
                    sequence,
                    epoch: self.journal.epoch,
                    lease_id: lease_id.clone(),
                    device_id: device_id.clone(),
                })
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Call in the same serialized worker turn before an adapter open or a
    /// bounded I/O step, with current authority for this connection's original
    /// credential. The worker must discard the result before yielding control.
    pub fn stand_channel_authorize(
        &mut self,
        context: &AccessContext,
        permit: &StandChannelPermit,
    ) -> Result<(), JournalError> {
        self.update_channel_authority(context, permit, false)
    }

    /// Mark successful adapter open before transport acceptance.
    pub fn stand_channel_opened(
        &mut self,
        context: &AccessContext,
        permit: &StandChannelPermit,
    ) -> Result<(), JournalError> {
        self.update_channel_authority(context, permit, true)
    }

    fn update_channel_authority(
        &mut self,
        context: &AccessContext,
        permit: &StandChannelPermit,
        opened: bool,
    ) -> Result<(), JournalError> {
        let now = self.channel_now(permit)?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                let lease = read_owned(&tx, &self.journal.catalog, context, &permit.lease_id, now)?;
                let state = channel_state(&tx, permit)?;
                if lease.deadline.as_nanos() <= now as u128 {
                    stands::revoke(
                        &tx,
                        self.journal.epoch,
                        None,
                        &permit.lease_id,
                        "expired",
                        started,
                    )?;
                }
                check_channel_access(
                    &tx,
                    self.journal.epoch,
                    &self.observations,
                    &lease,
                    &permit.device_id,
                )?;
                if !matches!(state.as_str(), "opening" | "open") {
                    return Err(ErrorCode::LeaseExpired.into());
                }
                if opened && state == "opening" {
                    tx.execute(
                        "UPDATE stand_channels SET state = 'open' WHERE sequence = ?1",
                        [permit.sequence],
                    )?;
                }
                Ok(lease.deadline)
            })();
            commit_domain(tx, operation)
        })();
        let deadline = self.outcome(result)?;
        if self.now()? as u128 >= deadline.as_nanos() {
            return Err(ErrorCode::LeaseExpired.into());
        }
        Ok(())
    }

    /// Credential loss invalidates the entire lease. A stopped permit is stale
    /// and cannot revoke a replacement channel, even within the same lease.
    pub fn stand_channel_revoke(
        &mut self,
        permit: &StandChannelPermit,
    ) -> Result<(), JournalError> {
        let now = self.channel_now(permit)?;
        self.transition_channel(permit, |tx, epoch, state, started| {
            if matches!(state, "opening" | "open" | "closing") {
                let deadline_ns: i64 = tx.query_row(
                    "SELECT deadline_ns FROM stand_leases WHERE id = ?1",
                    [permit.lease_id.as_str()],
                    |row| row.get(0),
                )?;
                let target = if now >= deadline_ns {
                    "expired"
                } else {
                    "revoked"
                };
                stands::revoke(tx, epoch, None, &permit.lease_id, target, started)?;
            }
            Ok(())
        })
    }

    /// Deny further I/O during a normal disconnect, without invalidating the
    /// lease. The group remains reserved until stop is confirmed.
    pub fn stand_channel_closing(
        &mut self,
        permit: &StandChannelPermit,
    ) -> Result<(), JournalError> {
        self.transition_channel(permit, |tx, _, state, _| {
            if matches!(state, "opening" | "open") {
                tx.execute(
                    "UPDATE stand_channels SET state = 'closing' WHERE sequence = ?1",
                    [permit.sequence],
                )?;
            }
            Ok(())
        })
    }

    /// Only call after the worker proves no old I/O can continue: the adapter
    /// is stopped, outstanding opens are settled, and old queues/buffers have
    /// been discarded. A client disconnect alone does not establish this.
    pub fn stand_channel_confirm_stopped(
        &mut self,
        permit: &StandChannelPermit,
    ) -> Result<(), JournalError> {
        self.transition_channel(permit, |tx, epoch, state, started| {
            if state == "uncertain" {
                return Err(ErrorCode::OutcomeUnknown.into());
            }
            if state != "stopped" {
                tx.execute(
                    "UPDATE stand_channels SET state = 'stopped' WHERE sequence = ?1",
                    [permit.sequence],
                )?;
                stands::finish_revocation(tx, epoch, None, &permit.lease_id, started)?;
            }
            Ok(())
        })
    }

    /// An uncertain stop blocks the whole stand, including after restart. A
    /// later channel callback is not local operator recovery evidence.
    pub fn stand_channel_uncertain(
        &mut self,
        permit: &StandChannelPermit,
    ) -> Result<(), JournalError> {
        self.transition_channel(permit, |tx, epoch, state, started| {
            if matches!(state, "opening" | "open" | "closing") {
                tx.execute(
                    "UPDATE stand_channels SET state = 'uncertain' WHERE sequence = ?1",
                    [permit.sequence],
                )?;
                stands::require_recovery(tx, epoch, &permit.lease_id, started)?;
            }
            Ok(())
        })
    }

    /// Server-driven expiry and bounded worker candidates (one per group).
    /// Neither the journal nor the tick retrieves or stores credentials.
    pub fn stand_tick(&mut self) -> Result<Vec<StandChannelCandidate>, JournalError> {
        self.require_stand_mode(true)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            stands::revoke_matching(&tx, self.journal.epoch, "expired", None, Some(now), started)?;
            let candidates = {
                let mut query = tx.prepare(
                    "SELECT channel.sequence, lease.epoch, channel.lease_id, channel.device_id,
                            channel.state = 'closing' OR lease.state <> 'active'
                        FROM stand_channels AS channel JOIN stand_leases AS lease ON lease.id = channel.lease_id
                        WHERE lease.epoch = ?1 AND channel.state IN ('opening', 'open', 'closing')
                        ORDER BY channel.sequence",
                )?;
                query
                    .query_map([self.journal.epoch], |row| {
                        Ok(StandChannelCandidate {
                            permit: StandChannelPermit {
                                scope: RuntimeScope(self.journal.runtime_scope.clone()),
                                sequence: row.get(0)?,
                                epoch: row.get(1)?,
                                lease_id: read_id(row, 2)?,
                                device_id: read_id(row, 3)?,
                            },
                            stop_required: row.get(4)?,
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            tx.commit()?;
            Ok(candidates)
        })();
        self.outcome(result)
    }

    fn channel_now(&mut self, permit: &StandChannelPermit) -> Result<i64, JournalError> {
        self.require_stand_mode(true)?;
        let now = self.now()?;
        if permit.epoch != self.journal.epoch
            || !Arc::ptr_eq(&permit.scope.0, &self.journal.runtime_scope)
        {
            return Err(ErrorCode::LeaseExpired.into());
        }
        Ok(now)
    }

    fn transition_channel(
        &mut self,
        permit: &StandChannelPermit,
        operation: impl FnOnce(&Connection, u64, &str, Instant) -> Result<(), JournalError>,
    ) -> Result<(), JournalError> {
        self.channel_now(permit)?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let state = channel_state(&tx, permit)?;
            operation(&tx, self.journal.epoch, &state, started)?;
            tx.commit()?;
            Ok(())
        })();
        self.outcome(result)
    }
}

fn channel_state(
    connection: &Connection,
    permit: &StandChannelPermit,
) -> Result<String, JournalError> {
    connection
        .query_row(
            "SELECT channel.state FROM stand_channels AS channel
             JOIN stand_leases AS lease ON lease.id = channel.lease_id
             WHERE sequence = ?1 AND lease.epoch = ?2 AND lease.id = ?3 AND channel.device_id = ?4",
            params![
                permit.sequence,
                permit.epoch,
                permit.lease_id.as_str(),
                permit.device_id.as_str()
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(ErrorCode::LeaseExpired.into())
}

fn check_channel_access(
    connection: &Connection,
    epoch: u64,
    observations: &std::collections::BTreeMap<String, crate::resources::DeviceObservation>,
    lease: &StandLease,
    device: &Id,
) -> Result<(), JournalError> {
    lease.require_active(epoch)?;
    let interface = lease
        .interfaces
        .iter()
        .find(|interface| {
            &interface.device_id == device
                && interface.capabilities.contains(&Capability::UartStream)
        })
        .ok_or(ErrorCode::Forbidden)?;
    stands::require_unblocked(connection, &lease.stand_id)?;
    require_ready(observations, device.as_str())?;
    if observations[device.as_str()].generation() != Some(interface.generation) {
        return Err(ErrorCode::IdentityChanged.into());
    }
    Ok(())
}
