mod channel;
mod data;
mod exchange;
mod inventory;
mod reconciliation;
mod stand_reconciliation;
pub use stand_reconciliation::StandReconciliationPlan;
mod stand;
pub use channel::{StandChannelCandidate, StandChannelPermit};
use data::*;
pub use data::{
    AccessContext, LeaseAuditAction, LeaseAuditEvent, LeaseGrant, LeaseMember, LeaseState,
};
pub use exchange::{ExchangeGrant, ExchangeSpec};
pub use inventory::{Availability, DeviceView};
pub use stand::{StandLease, StandLeaseInterface, StandLeaseState};

use super::{
    AuditAction, BlockReason, BlockRecord, Completion, JobRecord, JobState, JournalError,
    SafetyJournal, audit, block_group, owned_job, queue_in_transaction, read_jobs, require_state,
    require_unblocked, stands, start_in_transaction,
};
use crate::{
    clock::Clock,
    policy::{Action, authorize},
    resources::{DeviceCatalog, DeviceObservation, ObservationState},
};
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, ReadLimit, TtlSeconds};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use std::{collections::BTreeMap, path::Path, time::Instant};

/// Single-owner serialized core; owns no hardware adapter. Trusted synchronous
/// read callbacks run under its exclusive borrow through dispatch_read.
pub struct GatewayCore<C: Clock> {
    journal: SafetyJournal,
    observations: BTreeMap<String, DeviceObservation>,
    clock: C,
    last_now: i64,
    healthy: bool,
}

impl<C: Clock> GatewayCore<C> {
    pub fn open(path: &Path, catalog: DeviceCatalog, clock: C) -> Result<Self, JournalError> {
        Self::open_registered(path, catalog, false, clock)
    }

    /// Open a separate stand runtime using an already validated stand catalog.
    pub fn open_stand(path: &Path, catalog: DeviceCatalog, clock: C) -> Result<Self, JournalError> {
        Self::open_registered(path, catalog, true, clock)
    }

    fn open_registered(
        path: &Path,
        catalog: DeviceCatalog,
        stand_mode: bool,
        clock: C,
    ) -> Result<Self, JournalError> {
        let now =
            i64::try_from(clock.elapsed().as_nanos()).map_err(|_| JournalError::ClockInvalid)?;
        let observations = catalog
            .devices()
            .map(|device| {
                (
                    device.id().as_str().to_owned(),
                    DeviceObservation::default(),
                )
            })
            .collect();
        let journal = SafetyJournal::open_registered(path, catalog, stand_mode)?;
        Ok(Self {
            journal,
            observations,
            clock,
            last_now: now,
            healthy: true,
        })
    }

    pub fn epoch(&self) -> u64 {
        self.journal.epoch
    }

    fn require_stand_mode(&self, stand_mode: bool) -> Result<(), JournalError> {
        if self.journal.stand_mode == stand_mode {
            Ok(())
        } else {
            Err(ErrorCode::InvalidArgument.into())
        }
    }

    fn check_health(&self) -> Result<(), JournalError> {
        if self.healthy {
            Ok(())
        } else {
            Err(JournalError::Unavailable)
        }
    }

    fn now(&mut self) -> Result<i64, JournalError> {
        self.check_health()?;
        let now = i64::try_from(self.clock.elapsed().as_nanos()).ok();
        if let Some(now) = now.filter(|now| *now >= self.last_now) {
            self.last_now = now;
            Ok(now)
        } else {
            self.healthy = false;
            Err(JournalError::ClockInvalid)
        }
    }

    fn outcome<T>(&mut self, result: Result<T, JournalError>) -> Result<T, JournalError> {
        if matches!(&result, Err(error) if !matches!(error, JournalError::Domain(_))) {
            self.healthy = false;
        }
        result
    }

    /// Trusted adapter observation, never client input. Failure poisons this
    /// runtime: it must not continue with a stale in-memory identity after rollback.
    pub fn observe(
        &mut self,
        device_id: &str,
        state: ObservationState,
    ) -> Result<bool, JournalError> {
        self.check_health()?;
        let mut next = self
            .observations
            .get(device_id)
            .ok_or(ErrorCode::NotFound)?
            .clone();
        let changed = match next.update(state) {
            Ok(changed) => changed,
            Err(error) => {
                self.healthy = false;
                return Err(error.into());
            }
        };
        if !changed {
            return Ok(false);
        }
        let stand_now = if self.journal.stand_mode {
            Some(self.now()?)
        } else {
            None
        };
        let started = Instant::now();
        let result = (|| {
            let group_id = self.journal.catalog.device(device_id)?.group_id().as_str();
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if let Some(now) = stand_now {
                let stand = self
                    .journal
                    .catalog
                    .stand_for_group(group_id)?
                    .id()
                    .as_str();
                stands::revoke_matching(
                    &tx,
                    self.journal.epoch,
                    "expired",
                    Some(stand),
                    Some(now),
                    started,
                )?;
                stands::revoke_matching(
                    &tx,
                    self.journal.epoch,
                    "revoked",
                    Some(stand),
                    None,
                    started,
                )?;
            }
            retire_matching(
                &tx,
                self.journal.epoch,
                LeaseAuditAction::Invalidated,
                LeaseState::IdentityChanged,
                Some(group_id),
                None,
                started,
            )?;
            let jobs = read_jobs(
                &tx,
                "SELECT id, epoch, owner_id, device_id, group_id, state FROM jobs WHERE state IN ('queued', 'running') ORDER BY id",
            )?;
            for mut job in jobs
                .into_iter()
                .filter(|job| job.group_id.as_str() == group_id)
            {
                tx.execute(
                    "UPDATE jobs SET state = 'outcome_unknown' WHERE id = ?1",
                    [job.id.as_str()],
                )?;
                job.state = JobState::OutcomeUnknown;
                block_group(&tx, &job, BlockReason::ObservationChanged)?;
                audit(
                    &tx,
                    self.journal.epoch,
                    None,
                    &job,
                    AuditAction::ObservationChanged,
                    started,
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        self.outcome(result)?;
        self.observations.insert(device_id.to_owned(), next);
        Ok(true)
    }

    pub fn acquire(
        &mut self,
        context: &AccessContext,
        request: &AcquireRequest,
    ) -> Result<LeaseGrant, JournalError> {
        self.require_stand_mode(false)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let definition = self.journal.catalog.device(request.device_id.as_str())?;
            authorize(
                context.role,
                Action::Acquire,
                definition.kind(),
                definition.capabilities(),
            )?;
            require_ready(&self.observations, definition.id().as_str())?;
            let group = self.journal.catalog.group(definition.group_id().as_str())?;
            let snapshot =
                capture_members(&self.journal.catalog, &self.observations, group.members())?;
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                expire(&tx, self.journal.epoch, now, started)?;
                require_unblocked(&tx, group.id().as_str())?;
                let busy: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM leases WHERE group_id = ?1 AND state = 'active') OR EXISTS(SELECT 1 FROM jobs WHERE group_id = ?1 AND state IN ('queued', 'running'))", [group.id().as_str()], |row| row.get(0))?;
                if busy {
                    return Err(ErrorCode::Busy.into());
                }
                let previous: i64 = tx.query_row(
                    "SELECT next_lease FROM metadata WHERE singleton = 1",
                    [],
                    |row| row.get(0),
                )?;
                let next = previous
                    .checked_add(1)
                    .filter(|next| *next > 0)
                    .ok_or(JournalError::SequenceExhausted)?;
                tx.execute(
                    "UPDATE metadata SET next_lease = ?1 WHERE singleton = 1",
                    [next],
                )?;
                let lease = LeaseRow {
                    id: Id::try_from(format!("lease-{}-{next}", self.journal.epoch))?,
                    owner: context.journal.principal_id.clone(),
                    device: definition.id().clone(),
                    group: group.id().clone(),
                    epoch: self.journal.epoch,
                    deadline_ns: deadline(now, request.ttl_seconds)?,
                    state: LeaseState::Active,
                };
                tx.execute("INSERT INTO leases (id, epoch, owner_id, device_id, group_id, deadline_ns, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'active')", params![lease.id.as_str(), lease.epoch, lease.owner.as_str(), lease.device.as_str(), lease.group.as_str(), lease.deadline_ns])?;
                for member in &snapshot {
                    tx.execute("INSERT INTO lease_members (lease_id, device_id, generation, capabilities) VALUES (?1, ?2, ?3, ?4)", params![lease.id.as_str(), member.device_id.as_str(), member.generation, capability_mask(&member.capabilities)])?;
                }
                lease_audit(
                    &tx,
                    self.journal.epoch,
                    Some(context),
                    &lease,
                    LeaseAuditAction::Acquired,
                    started,
                )?;
                grant(&tx, &lease)
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    pub fn renew(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
        ttl: TtlSeconds,
    ) -> Result<LeaseGrant, JournalError> {
        self.require_stand_mode(false)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let checks = LeaseChecks {
                catalog: &self.journal.catalog,
                observations: &self.observations,
                epoch: self.journal.epoch,
                now,
                started,
            };
            let operation = (|| {
                let mut lease = checks.validate(&tx, context, lease_id, None, Action::Acquire)?;
                lease.deadline_ns = deadline(now, ttl)?;
                tx.execute(
                    "UPDATE leases SET deadline_ns = ?1 WHERE id = ?2",
                    params![lease.deadline_ns, lease.id.as_str()],
                )?;
                lease_audit(
                    &tx,
                    self.journal.epoch,
                    Some(context),
                    &lease,
                    LeaseAuditAction::Renewed,
                    started,
                )?;
                grant(&tx, &lease)
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Owner cleanup is allowed even after a role downgrade. This never stops a
    /// job, clears recovery evidence, or releases a successor's lease.
    pub fn release(&mut self, context: &AccessContext, lease_id: &Id) -> Result<(), JournalError> {
        self.require_stand_mode(false)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                owned_lease(&tx, context, lease_id)?;
                expire(&tx, self.journal.epoch, now, started)?;
                let lease = owned_lease(&tx, context, lease_id)?;
                if lease.state == LeaseState::Active {
                    retire(
                        &tx,
                        self.journal.epoch,
                        Some(context),
                        lease,
                        LeaseState::Released,
                        LeaseAuditAction::Released,
                        started,
                    )?;
                }
                Ok(())
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Validate logical identity, role/capability and configured request bounds
    /// before touching a backend. This is not a lease check or an I/O permit.
    pub fn validate_read_request(
        &self,
        context: &AccessContext,
        device_id: &str,
        limit: ReadLimit,
    ) -> Result<(), JournalError> {
        self.check_health()?;
        let definition = self.journal.catalog.device(device_id)?;
        authorize(
            context.role,
            Action::ReadLogs,
            definition.kind(),
            definition.capabilities(),
        )?;
        match definition.configuration() {
            crate::config::DeviceConfig::Uart { max_read_bytes, .. }
                if limit.get() <= u64::from(*max_read_bytes) =>
            {
                Ok(())
            }
            _ => Err(ErrorCode::InvalidArgument.into()),
        }
    }

    /// Serialized, non-transferable authorization for a synchronous log-buffer
    /// operation. No job is created and no reusable I/O permit escapes. The
    /// caller must refresh observations first and keep current authentication
    /// valid over this whole turn. Check TTL again after the validation commit.
    pub fn with_log_access<T>(
        &mut self,
        context: &AccessContext,
        device_id: &str,
        lease_id: &Id,
        limit: ReadLimit,
        operation: impl FnOnce() -> T,
    ) -> Result<T, JournalError> {
        self.validate_read_request(context, device_id, limit)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let checks = LeaseChecks {
                catalog: &self.journal.catalog,
                observations: &self.observations,
                epoch: self.journal.epoch,
                now,
                started,
            };
            let result = checks.validate_data(
                &tx,
                self.journal.stand_mode,
                context,
                lease_id,
                device_id,
                Action::ReadLogs,
            );
            commit_domain(tx, result)
        })();
        let deadline = self.outcome(result)?;
        if self.now()? >= deadline {
            return Err(ErrorCode::LeaseExpired.into());
        }
        Ok(operation())
    }

    /// Trusted local retention maintenance, not an access permit. Bounded by
    /// configured physical groups; expires leases before reporting live IDs.
    pub fn active_log_leases(&mut self) -> Result<Vec<Id>, JournalError> {
        let now = self.now()?;
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut query = if self.journal.stand_mode {
                stands::revoke_matching(
                    &tx,
                    self.journal.epoch,
                    "expired",
                    None,
                    Some(now),
                    Instant::now(),
                )?;
                tx.prepare("SELECT id FROM stand_leases WHERE state = 'active' AND epoch = ?1")?
            } else {
                expire(&tx, self.journal.epoch, now, Instant::now())?;
                tx.prepare("SELECT id FROM leases WHERE state = 'active' AND epoch = ?1")?
            };
            let ids = {
                query
                    .query_map([self.journal.epoch], |row| super::read_id(row, 0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            drop(query);
            tx.commit()?;
            Ok(ids)
        })();
        self.outcome(result)
    }

    /// Authorize and reserve a bounded read's journal entry. No UART I/O, ring
    /// buffer, public job creation or test-exchange contract is implemented here.
    pub fn queue_read(
        &mut self,
        context: &AccessContext,
        device_id: &str,
        lease_id: &Id,
    ) -> Result<JobRecord, JournalError> {
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let checks = LeaseChecks {
                catalog: &self.journal.catalog,
                observations: &self.observations,
                epoch: self.journal.epoch,
                now,
                started,
            };
            let operation = (|| {
                checks.validate(&tx, context, lease_id, Some(device_id), Action::ReadLogs)?;
                let definition = self.journal.catalog.device(device_id)?;
                let job = queue_in_transaction(
                    &tx,
                    self.journal.epoch,
                    &context.journal,
                    definition,
                    started,
                )?;
                tx.execute(
                    "INSERT INTO lease_jobs (job_id, lease_id) VALUES (?1, ?2)",
                    params![job.id.as_str(), lease_id.as_str()],
                )?;
                Ok(job)
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Durable preparation only, NOT a transferable I/O permit. Use dispatch_read
    /// in the same worker turn for a fresh lease/identity/TTL check and callback.
    /// No adapter call occurs in this method.
    pub fn start_read(&mut self, context: &AccessContext, job_id: &Id) -> Result<(), JournalError> {
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let checks = LeaseChecks {
                catalog: &self.journal.catalog,
                observations: &self.observations,
                epoch: self.journal.epoch,
                now,
                started,
            };
            let operation = (|| {
                let job = owned_job(&tx, &context.journal, job_id.as_str())?;
                let exchange: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM exchange_requests WHERE job_id = ?1)",
                    [job_id.as_str()],
                    |row| row.get(0),
                )?;
                if exchange {
                    return Err(ErrorCode::InvalidArgument.into());
                }
                require_state(&job, JobState::Queued)?;
                let lease: String = tx
                    .query_row(
                        "SELECT lease_id FROM lease_jobs WHERE job_id = ?1",
                        [job_id.as_str()],
                        |row| row.get(0),
                    )
                    .optional()?
                    .ok_or(ErrorCode::Forbidden)?;
                let lease = Id::try_from(lease).map_err(|_| JournalError::Unavailable)?;
                checks.validate(
                    &tx,
                    context,
                    &lease,
                    Some(job.device_id.as_str()),
                    Action::ReadLogs,
                )?;
                start_in_transaction(
                    &tx,
                    self.journal.epoch,
                    &context.journal,
                    job_id.as_str(),
                    started,
                )
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Execute a trusted synchronous adapter read under this serialized core
    /// borrow. Revalidate after durable start and sample TTL again AFTER the
    /// validation commit, immediately before the callback. Never give this Rust
    /// callback to a remote caller or use it to start detached/background work.
    /// The daemon must durably settle the result, even if its client disconnects.
    pub fn dispatch_read(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
        read: impl FnOnce() -> Result<Vec<u8>, ErrorCode>,
    ) -> Result<Result<Vec<u8>, ErrorCode>, JournalError> {
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let checks = LeaseChecks {
                catalog: &self.journal.catalog,
                observations: &self.observations,
                epoch: self.journal.epoch,
                now,
                started,
            };
            let operation = (|| {
                let job = owned_job(&tx, &context.journal, job_id.as_str())?;
                let exchange: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM exchange_requests WHERE job_id = ?1)",
                    [job_id.as_str()],
                    |row| row.get(0),
                )?;
                if exchange {
                    return Err(ErrorCode::InvalidArgument.into());
                }
                require_state(&job, JobState::Running)?;
                let lease: String = tx
                    .query_row(
                        "SELECT lease_id FROM lease_jobs WHERE job_id = ?1",
                        [job_id.as_str()],
                        |row| row.get(0),
                    )
                    .optional()?
                    .ok_or(ErrorCode::Forbidden)?;
                let lease = Id::try_from(lease).map_err(|_| JournalError::Unavailable)?;
                Ok(checks
                    .validate(
                        &tx,
                        context,
                        &lease,
                        Some(job.device_id.as_str()),
                        Action::ReadLogs,
                    )?
                    .deadline_ns)
            })();
            commit_domain(tx, operation)
        })();
        let deadline = self.outcome(result)?;
        if self.now()? >= deadline {
            return Err(ErrorCode::LeaseExpired.into());
        }
        Ok(read())
    }

    /// Trusted adapter callback only. Completion may arrive after expiry/release;
    /// late success after identity uncertainty still cannot clear a block.
    pub fn complete_read(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
        completion: Completion,
    ) -> Result<(), JournalError> {
        self.check_health()?;
        let result = (|| {
            owned_job(&self.journal.connection, &context.journal, job_id.as_str())?;
            let exchange: bool = self.journal.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM exchange_requests WHERE job_id = ?1)",
                [job_id.as_str()],
                |row| row.get(0),
            )?;
            if exchange {
                return Err(ErrorCode::InvalidArgument.into());
            }
            self.journal
                .record_finished(&context.journal, job_id.as_str(), completion)
        })();
        self.outcome(result)
    }

    pub fn cancel_read(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
    ) -> Result<(), JournalError> {
        self.check_health()?;
        let result = self
            .journal
            .cancel_queued(&context.journal, job_id.as_str());
        self.outcome(result)
    }

    pub fn job(&self, context: &AccessContext, job_id: &Id) -> Result<JobRecord, JournalError> {
        self.check_health()?;
        self.journal.job(&context.journal, job_id.as_str())
    }

    /// Internal local inspection, not an unrestricted network endpoint.
    pub fn blocked_group(&self, group_id: &str) -> Result<Option<BlockRecord>, JournalError> {
        self.journal.blocked_group(group_id)
    }
    pub fn lease_audit_events(&self) -> Result<Vec<LeaseAuditEvent>, JournalError> {
        read_lease_audit(&self.journal.connection)
    }
}

struct LeaseChecks<'a> {
    catalog: &'a DeviceCatalog,
    observations: &'a BTreeMap<String, DeviceObservation>,
    epoch: u64,
    now: i64,
    started: Instant,
}

impl LeaseChecks<'_> {
    fn validate_data(
        &self,
        connection: &Connection,
        stand_mode: bool,
        context: &AccessContext,
        lease_id: &Id,
        device_id: &str,
        action: Action,
    ) -> Result<i64, JournalError> {
        if !stand_mode {
            return self
                .validate(connection, context, lease_id, Some(device_id), action)
                .map(|lease| lease.deadline_ns);
        }
        let lease = stand::read_owned(connection, self.catalog, context, lease_id, self.now)?;
        let device = self.catalog.device(device_id)?;
        if lease.deadline.as_nanos() <= self.now as u128 {
            stands::revoke(
                connection,
                self.epoch,
                None,
                lease_id,
                "expired",
                self.started,
            )?;
        }
        lease.require_active(self.epoch)?;
        let interface = lease
            .interfaces
            .iter()
            .find(|interface| interface.device_id == *device.id())
            .ok_or(ErrorCode::Forbidden)?;
        authorize(
            context.role,
            action,
            interface.kind,
            &interface.capabilities,
        )?;
        stands::require_unblocked(connection, &lease.stand_id)?;
        require_ready(self.observations, device_id)?;
        if self.observations[device_id].generation() != Some(interface.generation) {
            return Err(ErrorCode::IdentityChanged.into());
        }
        if action == Action::TestExchange {
            let busy: bool = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM stand_channels WHERE group_id = ?1 AND state <> 'stopped')",
                [device.group_id().as_str()],
                |row| row.get(0),
            )?;
            if busy {
                return Err(ErrorCode::Busy.into());
            }
        }
        Ok(lease.deadline.as_nanos() as i64)
    }

    fn validate(
        &self,
        connection: &Connection,
        context: &AccessContext,
        lease_id: &Id,
        device_id: Option<&str>,
        action: Action,
    ) -> Result<LeaseRow, JournalError> {
        let original = owned_lease(connection, context, lease_id)?;
        let device = self
            .catalog
            .device(device_id.unwrap_or(original.device.as_str()))?;
        authorize(context.role, action, device.kind(), device.capabilities())?;
        if device.group_id() != &original.group {
            return Err(ErrorCode::Forbidden.into());
        }
        expire(connection, self.epoch, self.now, self.started)?;
        let lease = owned_lease(connection, context, lease_id)?;
        if lease.state == LeaseState::IdentityChanged {
            return Err(ErrorCode::IdentityChanged.into());
        }
        if lease.state != LeaseState::Active || lease.epoch != self.epoch {
            return Err(ErrorCode::LeaseExpired.into());
        }
        let current = capture_members(
            self.catalog,
            self.observations,
            self.catalog.group(lease.group.as_str())?.members(),
        )?;
        if current != members(connection, lease_id)? {
            retire(
                connection,
                self.epoch,
                None,
                lease,
                LeaseState::IdentityChanged,
                LeaseAuditAction::Invalidated,
                self.started,
            )?;
            return Err(ErrorCode::IdentityChanged.into());
        }
        require_ready(self.observations, device.id().as_str())?;
        require_unblocked(connection, lease.group.as_str())?;
        Ok(lease)
    }
}

fn capture_members(
    catalog: &DeviceCatalog,
    observations: &BTreeMap<String, DeviceObservation>,
    ids: &[Id],
) -> Result<Vec<LeaseMember>, JournalError> {
    ids.iter()
        .map(|id| {
            let definition = catalog.device(id.as_str())?;
            let generation = observations
                .get(id.as_str())
                .and_then(DeviceObservation::generation)
                .ok_or(ErrorCode::OutcomeUnknown)?;
            // Canonical capability order makes equivalent configurations compare equally.
            let mask = capability_mask(definition.capabilities());
            let ordered = capabilities(mask);
            Ok(LeaseMember {
                device_id: id.clone(),
                generation,
                capabilities: ordered,
            })
        })
        .collect()
}

fn require_ready(
    observations: &BTreeMap<String, DeviceObservation>,
    device_id: &str,
) -> Result<(), JournalError> {
    match observations
        .get(device_id)
        .ok_or(ErrorCode::NotFound)?
        .state()
    {
        ObservationState::Ready { .. } => Ok(()),
        ObservationState::Offline | ObservationState::Faulted => {
            Err(ErrorCode::DeviceOffline.into())
        }
    }
}

fn deadline(now: i64, ttl: TtlSeconds) -> Result<i64, JournalError> {
    now.checked_add((ttl.get() as i64) * 1_000_000_000)
        .ok_or(JournalError::ClockInvalid)
}

fn expire(
    connection: &Connection,
    epoch: u64,
    now: i64,
    started: Instant,
) -> Result<(), JournalError> {
    retire_matching(
        connection,
        epoch,
        LeaseAuditAction::Expired,
        LeaseState::Expired,
        None,
        Some(now),
        started,
    )
}

pub(super) fn recover_leases(
    connection: &Connection,
    epoch: u64,
    started: Instant,
) -> Result<(), JournalError> {
    retire_matching(
        connection,
        epoch,
        LeaseAuditAction::Recovered,
        LeaseState::Restarted,
        None,
        None,
        started,
    )
}

/// Expected domain rejection may follow a legitimate expiry/invalidation. Commit
/// that evidence, but roll back any storage/clock failure and stop the runtime.
fn commit_domain<T>(
    tx: Transaction<'_>,
    result: Result<T, JournalError>,
) -> Result<T, JournalError> {
    if result.is_ok() || matches!(&result, Err(JournalError::Domain(_))) {
        tx.commit()?;
    }
    result
}
