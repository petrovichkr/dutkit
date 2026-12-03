use super::{JournalError, read_id};
use crate::resources::DeviceCatalog;
use dutkit_protocol::{ErrorCode, Id};
use rusqlite::{Connection, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Canonical group -> stand registration. The caller validates the catalog;
/// storage also checks the partition on which mutual exclusion depends.
pub(super) fn registration(catalog: &DeviceCatalog) -> Result<BTreeMap<&str, &str>, JournalError> {
    let mut groups = BTreeMap::new();
    for stand in catalog.stands() {
        if stand.group_ids().is_empty() {
            return Err(ErrorCode::InvalidArgument.into());
        }
        for group in stand.group_ids() {
            if groups.insert(group.as_str(), stand.id().as_str()).is_some() {
                return Err(ErrorCode::InvalidArgument.into());
            }
        }
    }
    if groups.is_empty()
        || !groups
            .keys()
            .copied()
            .eq(catalog.groups().map(|group| group.id().as_str()))
    {
        return Err(ErrorCode::InvalidArgument.into());
    }
    Ok(groups)
}

pub(super) fn initialize(
    connection: &Connection,
    groups: &BTreeMap<&str, &str>,
) -> Result<(), JournalError> {
    connection.execute_batch(include_str!("stand_schema.sql"))?;
    for stand in groups.values().copied().collect::<BTreeSet<_>>() {
        connection.execute("INSERT INTO stands (id) VALUES (?1)", [stand])?;
    }
    for (group, stand) in groups {
        connection.execute(
            "INSERT INTO stand_groups (group_id, stand_id) VALUES (?1, ?2)",
            params![group, stand],
        )?;
    }
    Ok(())
}

pub(super) fn check_registration(
    connection: &Connection,
    groups: &BTreeMap<&str, &str>,
) -> Result<(), JournalError> {
    let mut query = connection.prepare("SELECT group_id, stand_id FROM stand_groups")?;
    let stored = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let mut query = connection.prepare("SELECT id FROM stands")?;
    let stored_stands = query
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    if stored
        .iter()
        .map(|(group, stand)| (group.as_str(), stand.as_str()))
        .ne(groups.iter().map(|(&group, &stand)| (group, stand)))
        || stored_stands
            .iter()
            .map(String::as_str)
            .ne(groups.values().copied().collect::<BTreeSet<_>>())
    {
        return Err(JournalError::RegistryChanged);
    }
    // Nothing in the stand slice writes legacy leases. Never let a v1 lease
    // record in a stand database become an alternate path to jobs or logs.
    let legacy: bool =
        connection.query_row("SELECT EXISTS(SELECT 1 FROM leases)", [], |row| row.get(0))?;
    if legacy {
        return Err(JournalError::IncompatibleDatabase);
    }
    connection.prepare(
        "SELECT lease_id, device_id, generation, kind, capabilities FROM stand_lease_interfaces LIMIT 0",
    )?;
    connection.prepare(
        "SELECT epoch, timestamp_unix_ms, duration_ms, principal_id, request_id, lease_id, action
         FROM stand_lease_audit LIMIT 0",
    )?;
    Ok(())
}

pub(super) fn require_unblocked(connection: &Connection, stand: &Id) -> Result<(), JournalError> {
    if is_blocked(connection, stand.as_str())? {
        Err(ErrorCode::OutcomeUnknown.into())
    } else {
        Ok(())
    }
}

pub(super) fn is_blocked(connection: &Connection, stand: &str) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM blocks JOIN stand_groups USING (group_id) WHERE stand_id = ?1
        )",
        [stand],
        |row| row.get(0),
    )
}

pub(super) fn audit(
    connection: &Connection,
    epoch: u64,
    context: Option<&super::JournalContext>,
    lease: &Id,
    action: &str,
    started: Instant,
) -> Result<(), JournalError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| JournalError::Unavailable)?
        .as_millis();
    let timestamp = i64::try_from(timestamp).map_err(|_| JournalError::Unavailable)?;
    let duration =
        i64::try_from(started.elapsed().as_millis()).map_err(|_| JournalError::Unavailable)?;
    connection.execute(
        "INSERT INTO stand_lease_audit
            (epoch, timestamp_unix_ms, duration_ms, principal_id, request_id, lease_id, action)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            epoch,
            timestamp,
            duration,
            context.map(|ctx| ctx.principal_id.as_str()),
            context.map(|ctx| ctx.request_id.as_str()),
            lease.as_str(),
            action,
        ],
    )?;
    Ok(())
}

pub(super) fn recover(
    connection: &Connection,
    epoch: u64,
    started: Instant,
) -> Result<(), JournalError> {
    retire_matching(connection, epoch, "restarted", None, None, started)
}

/// Storage-only retirement: this slice admits no stand I/O. Job recovery
/// blocks are independent records and must survive any lease transition.
pub(super) fn retire_matching(
    connection: &Connection,
    epoch: u64,
    state: &str,
    stand: Option<&str>,
    deadline: Option<i64>,
    started: Instant,
) -> Result<(), JournalError> {
    let mut query = connection.prepare(
        "UPDATE stand_leases SET state = ?1
         WHERE state = 'active'
            AND (?2 IS NULL OR stand_id = ?2)
            AND (?3 IS NULL OR deadline_ns <= ?3)
         RETURNING id",
    )?;
    let leases = query
        .query_map(params![state, stand, deadline], |row| read_id(row, 0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for lease in leases {
        audit(connection, epoch, None, &lease, state, started)?;
    }
    Ok(())
}
