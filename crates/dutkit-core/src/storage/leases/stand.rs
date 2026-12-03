use super::{
    AccessContext, GatewayCore, capabilities, capability_mask, commit_domain, deadline,
    require_ready,
};
use crate::{
    clock::Clock,
    policy::Role,
    resources::DeviceCatalog,
    storage::{JournalError, read_id, stands},
};
use dutkit_protocol::{Capability, DeviceKind, ErrorCode, Id, TtlSeconds};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandLeaseState {
    Active,
    Released,
    Expired,
    Revoked,
    Restarted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandLeaseInterface {
    pub device_id: Id,
    pub kind: DeviceKind,
    pub generation: u64,
    pub capabilities: Vec<Capability>,
}

/// Persisted ownership snapshot projected for the owner's current permissions.
/// It does not authorize channel access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StandLease {
    pub lease_id: Id,
    pub stand_id: Id,
    pub group_ids: Vec<Id>,
    pub epoch: u64,
    pub deadline: Duration,
    pub expires_in: Duration,
    pub state: StandLeaseState,
    pub interfaces: Vec<StandLeaseInterface>,
}

impl<C: Clock> GatewayCore<C> {
    pub fn stand_acquire(
        &mut self,
        context: &AccessContext,
        stand_id: &Id,
        ttl: TtlSeconds,
    ) -> Result<StandLease, JournalError> {
        self.require_stand_mode(true)?;
        require_tester(context)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                let stand = self.journal.catalog.stand(stand_id.as_str())?;
                stands::require_unblocked(&tx, stand_id)?;
                stands::retire_matching(
                    &tx,
                    self.journal.epoch,
                    "expired",
                    Some(stand_id.as_str()),
                    Some(now),
                    started,
                )?;
                let busy: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM stand_leases WHERE stand_id = ?1 AND state = 'active')
                         OR EXISTS(
                            SELECT 1 FROM jobs JOIN stand_groups USING (group_id)
                            WHERE stand_id = ?1 AND jobs.state IN ('queued', 'running')
                         )",
                    [stand_id.as_str()],
                    |row| row.get(0),
                )?;
                if busy {
                    return Err(ErrorCode::Busy.into());
                }
                let mut interfaces = Vec::new();
                for device in stand.members() {
                    require_ready(&self.observations, device.as_str())?;
                    let definition = self.journal.catalog.device(device.as_str())?;
                    let generation = self.observations[device.as_str()]
                        .generation()
                        .ok_or(ErrorCode::OutcomeUnknown)?;
                    interfaces.push(StandLeaseInterface {
                        device_id: device.clone(),
                        kind: definition.kind(),
                        generation,
                        capabilities: capabilities(capability_mask(definition.capabilities())),
                    });
                }
                let deadline_ns = deadline(now, ttl)?;
                let previous: i64 = tx.query_row(
                    "SELECT next_lease FROM metadata WHERE singleton = 1",
                    [],
                    |row| row.get(0),
                )?;
                let next = previous
                    .checked_add(1)
                    .filter(|next| *next > 0)
                    .ok_or(JournalError::SequenceExhausted)?;
                let lease_id = Id::try_from(format!("stand-lease-{}-{next}", self.journal.epoch))?;
                tx.execute(
                    "UPDATE metadata SET next_lease = ?1 WHERE singleton = 1",
                    [next],
                )?;
                tx.execute(
                    "INSERT INTO stand_leases (id, epoch, owner_id, stand_id, deadline_ns, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'active')",
                    params![
                        lease_id.as_str(),
                        self.journal.epoch,
                        context.journal.principal_id.as_str(),
                        stand_id.as_str(),
                        deadline_ns
                    ],
                )?;
                for interface in &mut interfaces {
                    tx.execute(
                        "INSERT INTO stand_lease_interfaces
                            (lease_id, device_id, generation, kind, capabilities)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![
                            lease_id.as_str(),
                            interface.device_id.as_str(),
                            interface.generation,
                            encode_kind(interface.kind),
                            capability_mask(&interface.capabilities)
                        ],
                    )?;
                    interface.capabilities.retain(|capability| {
                        capability_visible(
                            &self.journal.catalog,
                            context,
                            stand_id,
                            &interface.device_id,
                            *capability,
                        )
                    });
                }
                stands::audit(
                    &tx,
                    self.journal.epoch,
                    Some(&context.journal),
                    &lease_id,
                    "acquired",
                    started,
                )?;
                Ok(StandLease {
                    lease_id,
                    stand_id: stand_id.clone(),
                    group_ids: stand.group_ids().to_vec(),
                    epoch: self.journal.epoch,
                    deadline: Duration::from_nanos(deadline_ns as u64),
                    expires_in: Duration::from_secs(ttl.get()),
                    state: StandLeaseState::Active,
                    interfaces,
                })
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    pub fn stand_renew(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
        ttl: TtlSeconds,
    ) -> Result<StandLease, JournalError> {
        self.require_stand_mode(true)?;
        require_tester(context)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                let mut lease = read_owned(&tx, &self.journal.catalog, context, lease_id, now)?;
                if lease.state == StandLeaseState::Expired {
                    expire_lease(&tx, self.journal.epoch, lease_id, started)?;
                }
                if lease.state != StandLeaseState::Active || lease.epoch != self.journal.epoch {
                    return Err(ErrorCode::LeaseExpired.into());
                }
                stands::require_unblocked(&tx, &lease.stand_id)?;
                let deadline_ns = deadline(now, ttl)?;
                tx.execute(
                    "UPDATE stand_leases SET deadline_ns = ?1 WHERE id = ?2",
                    params![deadline_ns, lease_id.as_str()],
                )?;
                stands::audit(
                    &tx,
                    self.journal.epoch,
                    Some(&context.journal),
                    lease_id,
                    "renewed",
                    started,
                )?;
                lease.deadline = Duration::from_nanos(deadline_ns as u64);
                lease.expires_in = Duration::from_secs(ttl.get());
                Ok(lease)
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Releases the metadata-only reservation. The stand path admits no
    /// adapter work; a future I/O path must confirm stop before retirement.
    pub fn stand_release(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
    ) -> Result<StandLease, JournalError> {
        self.require_stand_mode(true)?;
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut lease = read_owned(&tx, &self.journal.catalog, context, lease_id, now)?;
            if lease.state == StandLeaseState::Expired {
                expire_lease(&tx, self.journal.epoch, lease_id, started)?;
            } else if lease.state == StandLeaseState::Active {
                stands::require_unblocked(&tx, &lease.stand_id)?;
                tx.execute(
                    "UPDATE stand_leases SET state = 'released' WHERE id = ?1",
                    [lease_id.as_str()],
                )?;
                stands::audit(
                    &tx,
                    self.journal.epoch,
                    Some(&context.journal),
                    lease_id,
                    "released",
                    started,
                )?;
                lease.state = StandLeaseState::Released;
                lease.expires_in = Duration::ZERO;
            }
            tx.commit()?;
            Ok(lease)
        })();
        self.outcome(result)
    }

    pub fn stand_get(
        &mut self,
        context: &AccessContext,
        lease_id: &Id,
    ) -> Result<StandLease, JournalError> {
        self.require_stand_mode(true)?;
        let now = self.now()?;
        let result = read_owned(
            &self.journal.connection,
            &self.journal.catalog,
            context,
            lease_id,
            now,
        );
        self.outcome(result)
    }

    pub fn stand_current(
        &mut self,
        context: &AccessContext,
        stand_id: &Id,
    ) -> Result<Option<StandLease>, JournalError> {
        self.require_stand_mode(true)?;
        let now = self.now()?;
        let connection = &self.journal.connection;
        let result = (|| {
            group_ids(connection, stand_id)?;
            let lease_id = connection
                .query_row(
                    "SELECT id FROM stand_leases WHERE stand_id = ?1 AND owner_id = ?2
                     AND state = 'active' AND epoch = ?3 AND deadline_ns > ?4",
                    params![
                        stand_id.as_str(),
                        context.journal.principal_id.as_str(),
                        self.journal.epoch,
                        now
                    ],
                    |row| read_id(row, 0),
                )
                .optional()?;
            lease_id
                .map(|lease_id| {
                    read_owned(connection, &self.journal.catalog, context, &lease_id, now)
                })
                .transpose()
        })();
        self.outcome(result)
    }
}

fn require_tester(context: &AccessContext) -> Result<(), JournalError> {
    if context.role != Role::Tester {
        return Err(ErrorCode::Forbidden.into());
    }
    Ok(())
}

fn expire_lease(
    connection: &Connection,
    epoch: u64,
    lease_id: &Id,
    started: Instant,
) -> Result<(), JournalError> {
    let updated = connection.execute(
        "UPDATE stand_leases SET state = 'expired' WHERE id = ?1 AND state = 'active'",
        [lease_id.as_str()],
    )?;
    if updated != 0 {
        stands::audit(connection, epoch, None, lease_id, "expired", started)?;
    }
    Ok(())
}

fn group_ids(connection: &Connection, stand_id: &Id) -> Result<Vec<Id>, JournalError> {
    let mut query = connection
        .prepare("SELECT group_id FROM stand_groups WHERE stand_id = ?1 ORDER BY group_id")?;
    let groups = query
        .query_map([stand_id.as_str()], |row| read_id(row, 0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if groups.is_empty() {
        return Err(ErrorCode::NotFound.into());
    }
    Ok(groups)
}

fn read_owned(
    connection: &Connection,
    catalog: &DeviceCatalog,
    context: &AccessContext,
    lease_id: &Id,
    now: i64,
) -> Result<StandLease, JournalError> {
    let (owner, stand_id, epoch, deadline_ns, stored_state) = connection
        .query_row(
            "SELECT owner_id, stand_id, epoch, deadline_ns, state
             FROM stand_leases WHERE id = ?1",
            [lease_id.as_str()],
            |row| {
                Ok((
                    read_id(row, 0)?,
                    read_id(row, 1)?,
                    row.get(2)?,
                    row.get::<_, u64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or(ErrorCode::NotFound)?;
    if owner != context.journal.principal_id {
        return Err(ErrorCode::Forbidden.into());
    }
    let state = match stored_state.as_str() {
        "active" if now as u64 >= deadline_ns => StandLeaseState::Expired,
        "active" => StandLeaseState::Active,
        "released" => StandLeaseState::Released,
        "expired" => StandLeaseState::Expired,
        "revoked" => StandLeaseState::Revoked,
        "restarted" => StandLeaseState::Restarted,
        _ => return Err(JournalError::Unavailable),
    };
    let mut query = connection.prepare(
        "SELECT device_id, generation, kind, capabilities FROM stand_lease_interfaces
         WHERE lease_id = ?1 ORDER BY device_id",
    )?;
    let interfaces = query
        .query_map([lease_id.as_str()], |row| {
            let device_id = read_id(row, 0)?;
            let mut configured = capabilities(row.get(3)?);
            configured.retain(|capability| {
                capability_visible(catalog, context, &stand_id, &device_id, *capability)
            });
            Ok(StandLeaseInterface {
                device_id,
                kind: decode_kind(&row.get::<_, String>(2)?)?,
                generation: row.get(1)?,
                capabilities: configured,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(StandLease {
        lease_id: lease_id.clone(),
        group_ids: group_ids(connection, &stand_id)?,
        stand_id,
        epoch,
        deadline: Duration::from_nanos(deadline_ns),
        expires_in: if state == StandLeaseState::Active {
            Duration::from_nanos(deadline_ns - now as u64)
        } else {
            Duration::ZERO
        },
        state,
        interfaces,
    })
}

pub(super) fn capability_visible(
    catalog: &DeviceCatalog,
    context: &AccessContext,
    stand_id: &Id,
    device_id: &Id,
    capability: Capability,
) -> bool {
    match capability {
        Capability::ReadLogs | Capability::ApprovedTestExchange => context.role == Role::Tester,
        Capability::Status | Capability::Inventory => true,
        Capability::UartStream => {
            context.role == Role::Tester
                && catalog.uart_stream_configured(
                    stand_id.as_str(),
                    device_id.as_str(),
                    &context.journal.principal_id,
                )
        }
    }
}

fn encode_kind(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Uart => "uart",
        DeviceKind::DebugProbe => "debug_probe",
        DeviceKind::Usb => "usb",
    }
}

fn decode_kind(kind: &str) -> rusqlite::Result<DeviceKind> {
    match kind {
        "uart" => Ok(DeviceKind::Uart),
        "debug_probe" => Ok(DeviceKind::DebugProbe),
        "usb" => Ok(DeviceKind::Usb),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}
