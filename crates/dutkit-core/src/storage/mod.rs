//! Daemon-owned synchronous persistence kernel, NOT an authorized execution API.
//! Callers must enforce authentication/policy/leases/identity before dispatch.
//! Recording a job never activates an adapter or constitutes permission to do so.
//! Keep this connection on the daemon's future blocking worker; never in the CLI.

pub(crate) mod leases;
mod reconciliation;
mod stands;
mod types;
pub use leases::{
    StandChannelCandidate, StandChannelPermit, StandLease, StandLeaseInterface, StandLeaseState,
    StandReconciliationPlan,
};
pub use reconciliation::{
    LocalOperatorConfirmation, MockStopEvidence, MockStopOutcome, ReconciliationPlan,
};
pub use types::{
    AuditAction, AuditEvent, BlockReason, BlockRecord, Completion, JobRecord, JobState,
    JournalContext, JournalError,
};

use crate::resources::DeviceCatalog;
use dutkit_protocol::{ErrorCode, Id};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use std::{
    fs::{File, OpenOptions},
    io::{ErrorKind, Read},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const APPLICATION_ID: i32 = i32::from_be_bytes(*b"DTKT");
const SCHEMA_VERSION: i64 = 3;
const STAND_SCHEMA_VERSION: i64 = 4;

/// Holds SQLite EXCLUSIVE locking mode for its entire lifetime. A second runtime
/// cannot mistake a live process's jobs for crashed jobs and run recovery on them.
#[derive(Debug)]
pub struct SafetyJournal {
    connection: Connection,
    // Drop SQLite first, then release the cooperating-runtime ownership lock.
    // The daemon must still protect the containing directory from replacement.
    _ownership: Option<File>,
    catalog: DeviceCatalog,
    epoch: u64,
    stand_mode: bool,
    runtime_scope: std::sync::Arc<()>,
}

impl SafetyJournal {
    /// Create an explicitly selected runtime DB or recover a compatible one.
    /// A foreign DB, future schema or changed group topology is never migrated.
    pub fn open(path: &Path, catalog: DeviceCatalog) -> Result<Self, JournalError> {
        Self::open_registered(path, catalog, false)
    }

    fn open_registered(
        path: &Path,
        catalog: DeviceCatalog,
        stand_mode: bool,
    ) -> Result<Self, JournalError> {
        let started = Instant::now();
        if path.as_os_str().is_empty() || path == Path::new(":memory:") {
            return Err(JournalError::Unavailable);
        }
        let stand_groups = if stand_mode {
            Some(stands::registration(&catalog)?)
        } else if catalog.stands().len() != 0 {
            return Err(ErrorCode::InvalidArgument.into());
        } else {
            None
        };
        let version_required = if stand_mode {
            STAND_SCHEMA_VERSION
        } else {
            SCHEMA_VERSION
        };
        #[cfg(target_os = "linux")]
        let ownership = {
            use std::os::unix::fs::MetadataExt;
            match std::fs::symlink_metadata(path) {
                Ok(database) if database.is_file() && database.nlink() == 1 => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                _ => return Err(JournalError::Unavailable),
            }
            // Serialize fresh stand DB creation with the header check of any
            // contender; an existing zero-byte stand file is not initialized.
            Some(lock_runtime_path(path)?)
        };
        #[cfg(not(target_os = "linux"))]
        let ownership = None;
        // The daemon must choose a private runtime directory. Create only a new
        // file with owner-only permissions; never chmod a pre-existing/foreign DB.
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let created = match options.open(path) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => false,
            Err(_) => return Err(JournalError::Unavailable),
        };
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let database =
                std::fs::symlink_metadata(path).map_err(|_| JournalError::Unavailable)?;
            if !database.is_file() || database.nlink() != 1 {
                return Err(JournalError::Unavailable);
            }
        }
        if stand_mode && !created {
            check_stand_header(path)?;
        }
        // Literal file paths only: no URI mode/cache parameters or SQLite's
        // default CREATE mode (which could recreate a vanished file as 0644).
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut connection = Connection::open_with_flags(path, flags).map_err(open_error)?;
        connection
            .busy_timeout(Duration::ZERO)
            .map_err(open_error)?;
        connection
            .pragma_update(None, "foreign_keys", true)
            .map_err(open_error)?;
        connection
            .query_row("PRAGMA locking_mode = EXCLUSIVE", [], |row| {
                row.get::<_, String>(0)
            })
            .map_err(open_error)?;
        connection
            .pragma_update(None, "synchronous", "FULL")
            .map_err(open_error)?;
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Exclusive)
            .map_err(open_error)?;
        let application_id: i32 = tx.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        let version: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if application_id == 0 && version == 0 && (!stand_mode || created) {
            let objects: i64 = tx.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
                [],
                |row| row.get(0),
            )?;
            if objects != 0 {
                return Err(JournalError::IncompatibleDatabase);
            }
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", version_required)?;
            for group in catalog.groups() {
                tx.execute(
                    "INSERT INTO resource_groups (id) VALUES (?1)",
                    [group.id().as_str()],
                )?;
            }
            for device in catalog.devices() {
                tx.execute(
                    "INSERT INTO registry (device_id, group_id) VALUES (?1, ?2)",
                    params![device.id().as_str(), device.group_id().as_str()],
                )?;
            }
            if let Some(groups) = &stand_groups {
                stands::initialize(&tx, groups)?;
                let schema = include_str!("job_binding_schema.sql")
                    .replace("REFERENCES leases(id)", "REFERENCES stand_leases(id)");
                tx.execute_batch(&schema)?;
            } else {
                tx.execute_batch(include_str!("job_binding_schema.sql"))?;
            }
        } else if application_id != APPLICATION_ID || version != version_required {
            return Err(JournalError::IncompatibleDatabase);
        }
        let integrity: String = tx.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        let broken_reference = tx
            .query_row("PRAGMA foreign_key_check", [], |_| Ok(()))
            .optional()?
            .is_some();
        if integrity != "ok" || broken_reference {
            return Err(JournalError::Unavailable);
        }
        // A claimed version is not sufficient if required exchange metadata is
        // absent. Prepare without mutating; startup rolls back on any failure.
        tx.prepare("SELECT principal_id, idempotency_key, job_id, device_id, lease_id, test_profile_id, timeout_ms, dispatched FROM exchange_requests LIMIT 0")?;
        check_topology(&tx, &catalog)?;
        if let Some(groups) = &stand_groups {
            stands::check_registration(&tx, groups)?;
        }
        let previous: i64 = tx.query_row(
            "SELECT epoch FROM metadata WHERE singleton = 1",
            [],
            |row| row.get(0),
        )?;
        let epoch = previous
            .checked_add(1)
            .filter(|epoch| *epoch > 0)
            .ok_or(JournalError::SequenceExhausted)?;
        tx.execute(
            "UPDATE metadata SET epoch = ?1 WHERE singleton = 1",
            [epoch],
        )?;
        leases::recover_leases(&tx, epoch as u64, started)?;
        if stand_mode {
            stands::cancel_unstarted_jobs(&tx, epoch as u64, None, started)?;
        }
        let unfinished = read_jobs(
            &tx,
            "SELECT id, epoch, owner_id, device_id, group_id, state FROM jobs WHERE state IN ('queued', 'running') ORDER BY id",
        )?;
        for mut job in unfinished {
            tx.execute(
                "UPDATE jobs SET state = 'outcome_unknown' WHERE id = ?1",
                [job.id.as_str()],
            )?;
            job.state = JobState::OutcomeUnknown;
            block_group(&tx, &job, BlockReason::RestartedOperation)?;
            if stand_mode {
                stands::recover_bound_job(&tx, epoch as u64, &job.id, started)?;
            }
            audit(
                &tx,
                epoch as u64,
                None,
                &job,
                AuditAction::Recovered,
                started,
            )?;
        }
        if stand_mode {
            stands::recover(&tx, epoch as u64, started)?;
        }
        tx.commit()?;
        Ok(Self {
            connection,
            _ownership: ownership,
            catalog,
            epoch: epoch as u64,
            stand_mode,
            runtime_scope: std::sync::Arc::new(()),
        })
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Persist preparation only. This does not acquire a lease or authorize I/O.
    /// Queue/start retries are deliberately not operation replay/deduplication.
    pub fn record_queued(
        &mut self,
        context: &JournalContext,
        device_id: &str,
    ) -> Result<JobRecord, JournalError> {
        let started = Instant::now();
        let definition = self.catalog.device(device_id)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let job = queue_in_transaction(&tx, self.epoch, context, definition, started)?;
        tx.commit()?;
        Ok(job)
    }

    /// Commit before dispatch. A lost reply is not permission to dispatch again.
    pub fn record_started(
        &mut self,
        context: &JournalContext,
        job_id: &str,
    ) -> Result<(), JournalError> {
        let started = Instant::now();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        start_in_transaction(&tx, self.epoch, context, job_id, started)?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted adapter confirmation only, not a remote endpoint. Uncertainty can
    /// never be cleared by a late success report; local reconciliation is separate.
    pub fn record_finished(
        &mut self,
        context: &JournalContext,
        job_id: &str,
        completion: Completion,
    ) -> Result<(), JournalError> {
        let started = Instant::now();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut job = owned_job(&tx, context, job_id)?;
        require_state(&job, JobState::Running)?;
        require_unblocked(&tx, job.group_id.as_str())?;
        let (state, block) = match completion {
            Completion::SafeSuccess => (JobState::Succeeded, None),
            Completion::SafeFailure => (JobState::Failed, None),
            Completion::Uncertain => (JobState::OutcomeUnknown, Some(BlockReason::UncertainResult)),
            Completion::CleanupFailed => {
                (JobState::OutcomeUnknown, Some(BlockReason::CleanupFailed))
            }
        };
        tx.execute(
            "UPDATE jobs SET state = ?1 WHERE id = ?2",
            params![state.as_str(), job_id],
        )?;
        job.state = state;
        if let Some(reason) = block {
            block_group(&tx, &job, reason)?;
            if self.stand_mode {
                stands::recover_bound_job(&tx, self.epoch, &job.id, started)?;
            }
        }
        audit(
            &tx,
            self.epoch,
            Some(context),
            &job,
            AuditAction::Finished,
            started,
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Cancel only a not-yet-dispatched job. Running work remains reserved until
    /// actual adapter confirmation; this method never claims a safe stop.
    pub fn cancel_queued(
        &mut self,
        context: &JournalContext,
        job_id: &str,
    ) -> Result<(), JournalError> {
        let started = Instant::now();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut job = owned_job(&tx, context, job_id)?;
        match job.state {
            JobState::Canceled => return Ok(()),
            JobState::Running => return Err(ErrorCode::Busy.into()),
            JobState::OutcomeUnknown => return Err(ErrorCode::OutcomeUnknown.into()),
            JobState::Succeeded | JobState::Failed => return Err(ErrorCode::InvalidArgument.into()),
            JobState::Queued => {}
        }
        tx.execute("UPDATE jobs SET state = 'canceled' WHERE id = ?1", [job_id])?;
        job.state = JobState::Canceled;
        audit(
            &tx,
            self.epoch,
            Some(context),
            &job,
            AuditAction::Canceled,
            started,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn job(&self, context: &JournalContext, job_id: &str) -> Result<JobRecord, JournalError> {
        owned_job(&self.connection, context, job_id)
    }

    /// Local orchestration view, not an unrestricted remote status endpoint.
    pub fn blocked_group(&self, group_id: &str) -> Result<Option<BlockRecord>, JournalError> {
        self.catalog.group(group_id)?;
        self.connection
            .query_row(
                "SELECT revision, group_id, job_id, reason FROM blocks WHERE group_id = ?1",
                [group_id],
                |row| {
                    Ok(BlockRecord {
                        revision: row.get(0)?,
                        group_id: read_id(row, 1)?,
                        job_id: read_id(row, 2)?,
                        reason: BlockReason::parse(&row.get::<_, String>(3)?)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Internal audit inspection; a future operator API must enforce local access
    /// and add bounded pagination/retention. Not exposed through HTTP/MCP.
    pub fn audit_events(&self) -> Result<Vec<AuditEvent>, JournalError> {
        let mut statement = self.connection.prepare("SELECT epoch, timestamp_unix_ms, duration_ms, principal_id, request_id, device_id, group_id, job_id, action, result FROM audit ORDER BY sequence")?;
        let events = statement
            .query_map([], |row| {
                Ok(AuditEvent {
                    epoch: row.get(0)?,
                    timestamp_unix_ms: row.get(1)?,
                    duration_ms: row.get(2)?,
                    principal_id: read_optional_id(row, 3)?,
                    request_id: read_optional_id(row, 4)?,
                    device_id: read_id(row, 5)?,
                    group_id: read_id(row, 6)?,
                    job_id: read_id(row, 7)?,
                    action: AuditAction::parse(&row.get::<_, String>(8)?)?,
                    result: JobState::parse(&row.get::<_, String>(9)?)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(events)
    }
}

// Check the fixed SQLite header before opening it read-write: even a
// transaction that is rolled back could trigger hot-journal recovery first.
// On Linux the cooperating runtime lock is already held and SQLite is not open.
fn check_stand_header(path: &Path) -> Result<(), JournalError> {
    let mut header = [0; 72];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|error| {
            if error.kind() == ErrorKind::UnexpectedEof {
                JournalError::IncompatibleDatabase
            } else {
                JournalError::Unavailable
            }
        })?;
    if &header[..16] != b"SQLite format 3\0"
        || header[60..64] != (STAND_SCHEMA_VERSION as i32).to_be_bytes()
        || header[68..72] != APPLICATION_ID.to_be_bytes()
    {
        return Err(JournalError::IncompatibleDatabase);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn lock_runtime_path(path: &Path) -> Result<File, JournalError> {
    use rustix::fs::{FlockOperation, OFlags, flock};
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    // Separate file: opening/closing ANY extra DB fd can drop SQLite's process-
    // scoped POSIX locks. Never lock the database fd, even for a rejected contender.
    // A private containing directory remains a required daemon precondition.
    let mut name = path.as_os_str().to_os_string();
    name.push(".dutkit-lock");
    let lock_path = Path::new(&name);
    match std::fs::symlink_metadata(lock_path) {
        Ok(metadata) if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() != 0 => {
            return Err(JournalError::Unavailable);
        }
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(JournalError::Unavailable),
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(lock_path)
        .map_err(|_| JournalError::Unavailable)?;
    let metadata = file.metadata().map_err(|_| JournalError::Unavailable)?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.len() != 0 {
        return Err(JournalError::Unavailable);
    }
    flock(&file, FlockOperation::NonBlockingLockExclusive).map_err(|error| {
        if error == rustix::io::Errno::WOULDBLOCK {
            JournalError::AlreadyOwned
        } else {
            JournalError::Unavailable
        }
    })?;
    Ok(file)
}

fn open_error(error: rusqlite::Error) -> JournalError {
    match error {
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(
                code.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            JournalError::AlreadyOwned
        }
        _ => JournalError::Unavailable,
    }
}

fn queue_in_transaction(
    connection: &Connection,
    epoch: u64,
    context: &JournalContext,
    definition: &crate::resources::DeviceDefinition,
    started: Instant,
) -> Result<JobRecord, JournalError> {
    require_unblocked(connection, definition.group_id().as_str())?;
    let active: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM jobs WHERE group_id = ?1 AND state IN ('queued', 'running'))",
        [definition.group_id().as_str()],
        |row| row.get(0),
    )?;
    if active {
        return Err(ErrorCode::Busy.into());
    }
    let previous: i64 = connection.query_row(
        "SELECT next_job FROM metadata WHERE singleton = 1",
        [],
        |row| row.get(0),
    )?;
    let next = previous
        .checked_add(1)
        .filter(|next| *next > 0)
        .ok_or(JournalError::SequenceExhausted)?;
    connection.execute(
        "UPDATE metadata SET next_job = ?1 WHERE singleton = 1",
        [next],
    )?;
    let job = JobRecord {
        id: Id::try_from(format!("job-{epoch}-{next}"))?,
        epoch,
        owner_id: context.principal_id.clone(),
        device_id: definition.id().clone(),
        group_id: definition.group_id().clone(),
        state: JobState::Queued,
    };
    connection.execute("INSERT INTO jobs (id, epoch, owner_id, request_id, device_id, group_id, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'queued')", params![job.id.as_str(), epoch, context.principal_id.as_str(), context.request_id.as_str(), job.device_id.as_str(), job.group_id.as_str()])?;
    audit(
        connection,
        epoch,
        Some(context),
        &job,
        AuditAction::Queued,
        started,
    )?;
    Ok(job)
}

fn start_in_transaction(
    connection: &Connection,
    epoch: u64,
    context: &JournalContext,
    job_id: &str,
    started: Instant,
) -> Result<(), JournalError> {
    let mut job = owned_job(connection, context, job_id)?;
    require_state(&job, JobState::Queued)?;
    require_unblocked(connection, job.group_id.as_str())?;
    if job.epoch != epoch {
        return Err(ErrorCode::OutcomeUnknown.into());
    }
    connection.execute("UPDATE jobs SET state = 'running' WHERE id = ?1", [job_id])?;
    job.state = JobState::Running;
    audit(
        connection,
        epoch,
        Some(context),
        &job,
        AuditAction::Started,
        started,
    )?;
    Ok(())
}

fn check_topology(connection: &Connection, catalog: &DeviceCatalog) -> Result<(), JournalError> {
    let mut statement =
        connection.prepare("SELECT device_id, group_id FROM registry ORDER BY device_id")?;
    let stored = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected: Vec<_> = catalog
        .devices()
        .map(|device| {
            (
                device.id().as_str().to_owned(),
                device.group_id().as_str().to_owned(),
            )
        })
        .collect();
    let mut statement = connection.prepare("SELECT id FROM resource_groups ORDER BY id")?;
    let stored_groups = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let expected_groups: Vec<_> = catalog
        .groups()
        .map(|group| group.id().as_str().to_owned())
        .collect();
    if stored != expected || stored_groups != expected_groups {
        return Err(JournalError::RegistryChanged);
    }
    Ok(())
}

fn read_id(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Id> {
    Id::try_from(row.get::<_, String>(index)?).map_err(|_| rusqlite::Error::InvalidQuery)
}

fn read_optional_id(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<Option<Id>> {
    row.get::<_, Option<String>>(index)?
        .map(|value| Id::try_from(value).map_err(|_| rusqlite::Error::InvalidQuery))
        .transpose()
}

fn read_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<JobRecord> {
    Ok(JobRecord {
        id: read_id(row, 0)?,
        epoch: row.get(1)?,
        owner_id: read_id(row, 2)?,
        device_id: read_id(row, 3)?,
        group_id: read_id(row, 4)?,
        state: JobState::parse(&row.get::<_, String>(5)?)?,
    })
}

fn read_jobs(connection: &Connection, sql: &str) -> Result<Vec<JobRecord>, JournalError> {
    let mut statement = connection.prepare(sql)?;
    Ok(statement
        .query_map([], read_job)?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn owned_job(
    connection: &Connection,
    context: &JournalContext,
    job_id: &str,
) -> Result<JobRecord, JournalError> {
    let job = connection
        .query_row(
            "SELECT id, epoch, owner_id, device_id, group_id, state FROM jobs WHERE id = ?1",
            [job_id],
            read_job,
        )
        .optional()?
        .ok_or(ErrorCode::NotFound)?;
    if job.owner_id != context.principal_id {
        return Err(ErrorCode::Forbidden.into());
    }
    Ok(job)
}

fn require_unblocked(connection: &Connection, group_id: &str) -> Result<(), JournalError> {
    let blocked: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM blocks WHERE group_id = ?1)",
        [group_id],
        |row| row.get(0),
    )?;
    if blocked {
        Err(ErrorCode::OutcomeUnknown.into())
    } else {
        Ok(())
    }
}

fn require_state(job: &JobRecord, expected: JobState) -> Result<(), JournalError> {
    if job.state == JobState::OutcomeUnknown {
        return Err(ErrorCode::OutcomeUnknown.into());
    }
    if job.state != expected {
        return Err(ErrorCode::InvalidArgument.into());
    }
    Ok(())
}

fn block_group(
    connection: &Connection,
    job: &JobRecord,
    reason: BlockReason,
) -> Result<(), JournalError> {
    connection.execute("INSERT INTO blocks (group_id, job_id, reason) VALUES (?1, ?2, ?3) ON CONFLICT(group_id) DO NOTHING", params![job.group_id.as_str(), job.id.as_str(), reason.as_str()])?;
    Ok(())
}

fn audit(
    connection: &Connection,
    epoch: u64,
    context: Option<&JournalContext>,
    job: &JobRecord,
    action: AuditAction,
    started: Instant,
) -> Result<(), JournalError> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| JournalError::Unavailable)?
        .as_millis();
    let timestamp = i64::try_from(timestamp).map_err(|_| JournalError::Unavailable)?;
    let duration =
        i64::try_from(started.elapsed().as_millis()).map_err(|_| JournalError::Unavailable)?;
    connection.execute("INSERT INTO audit (epoch, timestamp_unix_ms, duration_ms, principal_id, request_id, device_id, group_id, job_id, action, result) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)", params![epoch, timestamp, duration, context.map(|ctx| ctx.principal_id.as_str()), context.map(|ctx| ctx.request_id.as_str()), job.device_id.as_str(), job.group_id.as_str(), job.id.as_str(), action.as_str(), job.state.as_str()])?;
    Ok(())
}
