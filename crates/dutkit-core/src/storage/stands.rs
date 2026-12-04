use super::{AuditAction, JobState, JournalError, read_id, read_job};
use crate::resources::DeviceCatalog;
use dutkit_protocol::{ErrorCode, Id};
use rusqlite::{Connection, OptionalExtension, params};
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
    // The metadata-only development layout also used header version 4. It
    // cannot be adopted implicitly; it has no durable channel state.
    if connection
        .prepare(
            "SELECT sequence, lease_id, device_id, group_id, stand_channels.state, revoke_target
             FROM stand_channels JOIN stand_leases ON stand_leases.id = stand_channels.lease_id
             LIMIT 0",
        )
        .is_err()
    {
        return Err(JournalError::IncompatibleDatabase);
    }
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
         ) OR EXISTS (
            SELECT 1 FROM stand_leases WHERE stand_id = ?1 AND state = 'recovery_required'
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
    let inserted = connection.execute(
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
    if inserted != 1 {
        return Err(JournalError::Unavailable);
    }
    Ok(())
}

pub(super) fn recover(
    connection: &Connection,
    epoch: u64,
    started: Instant,
) -> Result<(), JournalError> {
    let mut query = connection.prepare(
        "SELECT id FROM stand_leases WHERE state = 'revoking' OR (
            state = 'active' AND EXISTS (
                SELECT 1 FROM stand_channels WHERE lease_id = stand_leases.id AND state <> 'stopped'
            )
         )",
    )?;
    let leases = query
        .query_map([], |row| read_id(row, 0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for lease in leases {
        require_recovery(connection, epoch, &lease, started)?;
    }
    connection.execute(
        "UPDATE stand_channels SET state = 'uncertain' WHERE state IN ('opening', 'open', 'closing')",
        [],
    )?;
    revoke_matching(connection, epoch, "restarted", None, None, started)
}

pub(super) fn revoke_matching(
    connection: &Connection,
    epoch: u64,
    state: &str,
    stand: Option<&str>,
    deadline: Option<i64>,
    started: Instant,
) -> Result<(), JournalError> {
    let mut query = connection.prepare(
        "SELECT id FROM stand_leases WHERE state = 'active'
            AND (?1 IS NULL OR stand_id = ?1)
            AND (?2 IS NULL OR deadline_ns <= ?2)
         ORDER BY id",
    )?;
    let leases = query
        .query_map(params![stand, deadline], |row| read_id(row, 0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for lease in leases {
        revoke(connection, epoch, None, &lease, state, started)?;
    }
    Ok(())
}

pub(super) fn revoke(
    connection: &Connection,
    epoch: u64,
    context: Option<&super::JournalContext>,
    lease: &Id,
    target: &str,
    started: Instant,
) -> Result<(), JournalError> {
    let changed = connection.execute(
        "UPDATE stand_leases SET state = 'revoking', revoke_target = ?2
         WHERE id = ?1 AND state = 'active'",
        params![lease.as_str(), target],
    )?;
    if changed != 0 {
        cancel_unstarted_jobs(connection, epoch, Some(lease), started)?;
        let running: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs JOIN lease_jobs ON job_id = jobs.id
             WHERE lease_id = ?1 AND state = 'running')",
            [lease.as_str()],
            |row| row.get(0),
        )?;
        if running {
            return require_recovery(connection, epoch, lease, started);
        }
        if pending_channels(connection, lease)? {
            audit(connection, epoch, context, lease, "revoking", started)?;
        } else {
            finish_revocation(connection, epoch, context, lease, started)?;
        }
    }
    Ok(())
}

pub(super) fn pending_channels(connection: &Connection, lease: &Id) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM stand_channels WHERE lease_id = ?1 AND state <> 'stopped')",
        [lease.as_str()],
        |row| row.get(0),
    )
}

pub(super) fn finish_revocation(
    connection: &Connection,
    epoch: u64,
    context: Option<&super::JournalContext>,
    lease: &Id,
    started: Instant,
) -> Result<(), JournalError> {
    let finished: Option<String> = connection
        .query_row(
            "UPDATE stand_leases SET state = revoke_target, revoke_target = NULL
             WHERE id = ?1 AND state = 'revoking' AND NOT EXISTS (
                 SELECT 1 FROM stand_channels WHERE lease_id = ?1 AND state <> 'stopped'
             ) AND NOT EXISTS (
                 SELECT 1 FROM jobs JOIN lease_jobs ON job_id = jobs.id
                 WHERE lease_id = ?1 AND state IN ('queued', 'running')
             )
             RETURNING state",
            [lease.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(state) = finished {
        audit(connection, epoch, context, lease, &state, started)?;
    }
    Ok(())
}

pub(super) fn require_recovery(
    connection: &Connection,
    epoch: u64,
    lease: &Id,
    started: Instant,
) -> Result<(), JournalError> {
    let changed = connection.execute(
        "UPDATE stand_leases SET state = 'recovery_required', revoke_target = NULL
         WHERE id = ?1 AND state IN ('active', 'revoking')",
        [lease.as_str()],
    )?;
    if changed != 0 {
        cancel_unstarted_jobs(connection, epoch, Some(lease), started)?;
        audit(connection, epoch, None, lease, "recovery_required", started)?;
    }
    Ok(())
}

pub(super) fn recover_bound_job(
    connection: &Connection,
    epoch: u64,
    job: &Id,
    started: Instant,
) -> Result<(), JournalError> {
    let lease = connection
        .query_row(
            "SELECT lease_id FROM lease_jobs WHERE job_id = ?1",
            [job.as_str()],
            |row| read_id(row, 0),
        )
        .optional()?;
    if let Some(lease) = lease {
        require_recovery(connection, epoch, &lease, started)?;
    }
    Ok(())
}

/// A durable exchange dispatch marker distinguishes queued/prepared work
/// from I/O that may already have reached the device. Retain the job and key.
pub(super) fn cancel_unstarted_jobs(
    connection: &Connection,
    epoch: u64,
    lease: Option<&Id>,
    started: Instant,
) -> Result<(), JournalError> {
    let mut query = connection.prepare(
        "SELECT jobs.id, jobs.epoch, jobs.owner_id, jobs.device_id, jobs.group_id, jobs.state
         FROM jobs JOIN lease_jobs ON lease_jobs.job_id = jobs.id
         JOIN exchange_requests ON exchange_requests.job_id = jobs.id
         WHERE (?1 IS NULL OR lease_jobs.lease_id = ?1)
           AND jobs.state IN ('queued', 'running') AND exchange_requests.dispatched = 0
         ORDER BY jobs.id",
    )?;
    let jobs = query
        .query_map([lease.map(Id::as_str)], read_job)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for mut job in jobs {
        connection.execute(
            "UPDATE jobs SET state = 'canceled' WHERE id = ?1",
            [job.id.as_str()],
        )?;
        job.state = JobState::Canceled;
        super::audit(
            connection,
            epoch,
            None,
            &job,
            AuditAction::Canceled,
            started,
        )?;
    }
    Ok(())
}
