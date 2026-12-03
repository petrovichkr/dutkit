use crate::{
    policy::Role,
    storage::{JournalContext, JournalError, read_id, read_optional_id},
};
use dutkit_protocol::{Capability, Id};
use rusqlite::{Connection, OptionalExtension, params};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Construct only from trusted authentication. Not deserialized tool arguments.
pub struct AccessContext {
    pub(super) journal: JournalContext,
    pub(super) role: Role,
}

impl AccessContext {
    pub fn new(principal_id: Id, role: Role, request_id: Id) -> Self {
        Self {
            journal: JournalContext::new(principal_id, request_id),
            role,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseMember {
    pub device_id: Id,
    pub generation: u64,
    pub capabilities: Vec<Capability>,
}

/// Internal process-monotonic deadline, NOT a UTC transport timestamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseGrant {
    pub lease_id: Id,
    pub group_id: Id,
    pub epoch: u64,
    pub deadline: Duration,
    pub members: Vec<LeaseMember>,
}

macro_rules! lease_enum {
    ($name:ident { $($variant:ident => $value:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($variant),+ }
        impl $name {
            pub(super) fn as_str(self) -> &'static str { match self { $(Self::$variant => $value),+ } }
            pub(super) fn parse(value: &str) -> rusqlite::Result<Self> {
                match value { $($value => Ok(Self::$variant)),+, _ => Err(rusqlite::Error::InvalidQuery) }
            }
        }
    };
}
lease_enum!(LeaseState {
    Active => "active", Released => "released", Expired => "expired",
    IdentityChanged => "identity_changed", Restarted => "restarted",
});
lease_enum!(LeaseAuditAction {
    Acquired => "acquired", Renewed => "renewed", Released => "released",
    Expired => "expired", Invalidated => "invalidated", Recovered => "recovered",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseAuditEvent {
    pub epoch: u64,
    pub timestamp_unix_ms: u64,
    pub duration_ms: u64,
    pub principal_id: Option<Id>,
    pub request_id: Option<Id>,
    pub device_id: Id,
    pub group_id: Id,
    pub lease_id: Id,
    pub action: LeaseAuditAction,
    pub result: LeaseState,
}

pub(super) struct LeaseRow {
    pub id: Id,
    pub owner: Id,
    pub device: Id,
    pub group: Id,
    pub epoch: u64,
    pub deadline_ns: i64,
    pub state: LeaseState,
}

fn decode_lease(row: &rusqlite::Row<'_>) -> rusqlite::Result<LeaseRow> {
    Ok(LeaseRow {
        id: read_id(row, 0)?,
        owner: read_id(row, 1)?,
        device: read_id(row, 2)?,
        group: read_id(row, 3)?,
        epoch: row.get(4)?,
        deadline_ns: row.get(5)?,
        state: LeaseState::parse(&row.get::<_, String>(6)?)?,
    })
}

pub(super) fn owned_lease(
    connection: &Connection,
    context: &AccessContext,
    lease_id: &Id,
) -> Result<LeaseRow, JournalError> {
    let lease = connection.query_row("SELECT id, owner_id, device_id, group_id, epoch, deadline_ns, state FROM leases WHERE id = ?1", [lease_id.as_str()], decode_lease).optional()?.ok_or(dutkit_protocol::ErrorCode::NotFound)?;
    if lease.owner != context.journal.principal_id {
        return Err(dutkit_protocol::ErrorCode::Forbidden.into());
    }
    Ok(lease)
}

pub(super) fn members(
    connection: &Connection,
    lease_id: &Id,
) -> Result<Vec<LeaseMember>, JournalError> {
    let mut statement = connection.prepare("SELECT device_id, generation, capabilities FROM lease_members WHERE lease_id = ?1 ORDER BY device_id")?;
    Ok(statement
        .query_map([lease_id.as_str()], |row| {
            let bits: u8 = row.get(2)?;
            Ok(LeaseMember {
                device_id: read_id(row, 0)?,
                generation: row.get(1)?,
                capabilities: capabilities(bits),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

pub(super) fn grant(connection: &Connection, lease: &LeaseRow) -> Result<LeaseGrant, JournalError> {
    Ok(LeaseGrant {
        lease_id: lease.id.clone(),
        group_id: lease.group.clone(),
        epoch: lease.epoch,
        deadline: Duration::from_nanos(
            lease
                .deadline_ns
                .try_into()
                .map_err(|_| JournalError::Unavailable)?,
        ),
        members: members(connection, &lease.id)?,
    })
}

const CAPABILITIES: [Capability; 5] = [
    Capability::ReadLogs,
    Capability::ApprovedTestExchange,
    Capability::Status,
    Capability::Inventory,
    Capability::UartStream,
];

pub(super) fn capability_mask(capabilities: &[Capability]) -> u8 {
    CAPABILITIES
        .iter()
        .enumerate()
        .fold(0, |mask, (index, capability)| {
            if capabilities.contains(capability) {
                mask | (1 << index)
            } else {
                mask
            }
        })
}

pub(super) fn capabilities(mask: u8) -> Vec<Capability> {
    CAPABILITIES
        .into_iter()
        .enumerate()
        .filter_map(|(index, capability)| (mask & (1 << index) != 0).then_some(capability))
        .collect()
}

pub(super) fn lease_audit(
    connection: &Connection,
    epoch: u64,
    context: Option<&AccessContext>,
    lease: &LeaseRow,
    action: LeaseAuditAction,
    started: Instant,
) -> Result<(), JournalError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| JournalError::Unavailable)?
        .as_millis();
    let timestamp = i64::try_from(timestamp).map_err(|_| JournalError::Unavailable)?;
    let duration =
        i64::try_from(started.elapsed().as_millis()).map_err(|_| JournalError::Unavailable)?;
    connection.execute("INSERT INTO lease_audit (epoch, timestamp_unix_ms, duration_ms, principal_id, request_id, device_id, group_id, lease_id, action, result) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)", params![epoch, timestamp, duration, context.map(|ctx| ctx.journal.principal_id.as_str()), context.map(|ctx| ctx.journal.request_id.as_str()), lease.device.as_str(), lease.group.as_str(), lease.id.as_str(), action.as_str(), lease.state.as_str()])?;
    Ok(())
}

pub(super) fn retire(
    connection: &Connection,
    epoch: u64,
    context: Option<&AccessContext>,
    mut lease: LeaseRow,
    state: LeaseState,
    action: LeaseAuditAction,
    started: Instant,
) -> Result<(), JournalError> {
    connection.execute(
        "UPDATE leases SET state = ?1 WHERE id = ?2",
        params![state.as_str(), lease.id.as_str()],
    )?;
    lease.state = state;
    lease_audit(connection, epoch, context, &lease, action, started)
}

pub(super) fn retire_matching(
    connection: &Connection,
    epoch: u64,
    action: LeaseAuditAction,
    state: LeaseState,
    group: Option<&str>,
    deadline: Option<i64>,
    started: Instant,
) -> Result<(), JournalError> {
    let mut statement = connection.prepare("SELECT id, owner_id, device_id, group_id, epoch, deadline_ns, state FROM leases WHERE state = 'active' AND (?1 IS NULL OR group_id = ?1) AND (?2 IS NULL OR deadline_ns <= ?2) ORDER BY id")?;
    let leases = statement
        .query_map(params![group, deadline], decode_lease)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for lease in leases {
        retire(connection, epoch, None, lease, state, action, started)?;
    }
    Ok(())
}

pub(super) fn read_lease_audit(
    connection: &Connection,
) -> Result<Vec<LeaseAuditEvent>, JournalError> {
    let mut statement = connection.prepare("SELECT epoch, timestamp_unix_ms, duration_ms, principal_id, request_id, device_id, group_id, lease_id, action, result FROM lease_audit ORDER BY sequence")?;
    Ok(statement
        .query_map([], |row| {
            Ok(LeaseAuditEvent {
                epoch: row.get(0)?,
                timestamp_unix_ms: row.get(1)?,
                duration_ms: row.get(2)?,
                principal_id: read_optional_id(row, 3)?,
                request_id: read_optional_id(row, 4)?,
                device_id: read_id(row, 5)?,
                group_id: read_id(row, 6)?,
                lease_id: read_id(row, 7)?,
                action: LeaseAuditAction::parse(&row.get::<_, String>(8)?)?,
                result: LeaseState::parse(&row.get::<_, String>(9)?)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}
