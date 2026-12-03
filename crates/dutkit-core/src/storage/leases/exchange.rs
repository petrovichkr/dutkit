use super::*;

/// Fixed-profile metadata only. The trusted worker resolves this identifier to
/// an explicitly configured synthetic profile; this is never an arbitrary I/O
/// command, payload or path. Transport parsing is deliberately outside core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeSpec {
    pub device_id: Id,
    pub lease_id: Id,
    pub test_profile_id: Id,
    pub timeout_ms: u64,
    pub idempotency_key: Id,
}

impl ExchangeSpec {
    fn validate(&self) -> Result<(), JournalError> {
        if !(100..=5000).contains(&self.timeout_ms) {
            return Err(ErrorCode::InvalidArgument.into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExchangeGrant {
    pub job: JobRecord,
    pub created: bool,
}

impl<C: Clock> GatewayCore<C> {
    /// Atomic, principal-scoped deduplication. Replays enforce current policy
    /// but intentionally precede live lease/identity checks: an old lease after
    /// restart must still resolve to the original unknown job, never new I/O.
    /// The caller validates configured fixed-profile existence before queuing.
    pub fn queue_exchange(
        &mut self,
        context: &AccessContext,
        spec: &ExchangeSpec,
    ) -> Result<ExchangeGrant, JournalError> {
        let now = self.now()?;
        spec.validate()?;
        let started = Instant::now();
        let result = (|| {
            let definition = self.journal.catalog.device(spec.device_id.as_str())?;
            authorize(
                context.role,
                Action::TestExchange,
                definition.kind(),
                definition.capabilities(),
            )?;
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                let existing: Option<String> = tx.query_row(
                    "SELECT job_id FROM exchange_requests WHERE principal_id = ?1 AND idempotency_key = ?2",
                    params![context.journal.principal_id.as_str(), spec.idempotency_key.as_str()],
                    |row| row.get(0),
                ).optional()?;
                if let Some(job_id) = existing {
                    let job = owned_job(&tx, &context.journal, &job_id)?;
                    if read_spec(&tx, context, &job)? != *spec {
                        return Err(ErrorCode::InvalidArgument.into());
                    }
                    return Ok(ExchangeGrant {
                        job,
                        created: false,
                    });
                }
                let checks = LeaseChecks {
                    catalog: &self.journal.catalog,
                    observations: &self.observations,
                    epoch: self.journal.epoch,
                    now,
                    started,
                };
                checks.validate_data(
                    &tx,
                    self.journal.stand_mode,
                    context,
                    &spec.lease_id,
                    spec.device_id.as_str(),
                    Action::TestExchange,
                )?;
                let job = queue_in_transaction(
                    &tx,
                    self.journal.epoch,
                    &context.journal,
                    definition,
                    started,
                )?;
                tx.execute(
                    "INSERT INTO lease_jobs (job_id, lease_id) VALUES (?1, ?2)",
                    params![job.id.as_str(), spec.lease_id.as_str()],
                )?;
                tx.execute("INSERT INTO exchange_requests (principal_id, idempotency_key, job_id, device_id, lease_id, test_profile_id, timeout_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)", params![context.journal.principal_id.as_str(), spec.idempotency_key.as_str(), job.id.as_str(), spec.device_id.as_str(), spec.lease_id.as_str(), spec.test_profile_id.as_str(), spec.timeout_ms])?;
                Ok(ExchangeGrant { job, created: true })
            })();
            commit_domain(tx, operation)
        })();
        self.outcome(result)
    }

    /// Owner-only metadata lookup for the trusted worker, not an I/O permit.
    pub fn exchange_spec(
        &self,
        context: &AccessContext,
        job_id: &Id,
    ) -> Result<ExchangeSpec, JournalError> {
        self.check_health()?;
        let job = owned_job(&self.journal.connection, &context.journal, job_id.as_str())?;
        read_spec(&self.journal.connection, context, &job)
    }

    /// Owner cleanup only. A queued cancellation retains its idempotency key;
    /// running or uncertain work cannot be declared stopped by this operation.
    pub fn cancel_exchange(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
    ) -> Result<(), JournalError> {
        self.exchange_spec(context, job_id)?;
        let result = self
            .journal
            .cancel_queued(&context.journal, job_id.as_str());
        self.outcome(result)
    }

    /// Durable preparation only. Dispatch still checks current exchange policy,
    /// lease/group/identity/TTL; a successful start is not a transferable permit.
    pub fn start_exchange(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
    ) -> Result<(), JournalError> {
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let operation = (|| {
                let job = owned_job(&tx, &context.journal, job_id.as_str())?;
                let spec = read_spec(&tx, context, &job)?;
                let checks = LeaseChecks {
                    catalog: &self.journal.catalog,
                    observations: &self.observations,
                    epoch: self.journal.epoch,
                    now,
                    started,
                };
                checks.validate_data(
                    &tx,
                    self.journal.stand_mode,
                    context,
                    &spec.lease_id,
                    spec.device_id.as_str(),
                    Action::TestExchange,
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

    /// One-shot trusted synchronous callback, never detached work. The worker
    /// must keep authentication fresh and resolve only configured mock profiles.
    /// It must enforce the stored timeout and report uncertainty unless safe
    /// termination is established; core cannot interrupt a synchronous callback.
    /// A durable dispatched marker precedes the callback: neither a panic nor a
    /// lost reply permits retry. Crash recovery preserves unknown + group block.
    /// No raw UART output is persisted; only the bounded completion enum is used.
    pub fn dispatch_exchange(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
        operation: impl FnOnce() -> Completion,
    ) -> Result<JobRecord, JournalError> {
        let now = self.now()?;
        let started = Instant::now();
        let result = (|| {
            let tx = self
                .journal
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = (|| {
                let job = owned_job(&tx, &context.journal, job_id.as_str())?;
                let spec = read_spec(&tx, context, &job)?;
                let checks = LeaseChecks {
                    catalog: &self.journal.catalog,
                    observations: &self.observations,
                    epoch: self.journal.epoch,
                    now,
                    started,
                };
                let deadline_ns = checks.validate_data(
                    &tx,
                    self.journal.stand_mode,
                    context,
                    &spec.lease_id,
                    spec.device_id.as_str(),
                    Action::TestExchange,
                )?;
                require_state(&job, JobState::Running)?;
                let changed = tx.execute("UPDATE exchange_requests SET dispatched = 1 WHERE job_id = ?1 AND dispatched = 0", [job_id.as_str()])?;
                if changed != 1 {
                    return Err(ErrorCode::OutcomeUnknown.into());
                }
                Ok(deadline_ns)
            })();
            commit_domain(tx, result)
        })();
        let deadline = match self.outcome(result) {
            Ok(deadline) => deadline,
            Err(JournalError::Domain(code)) => {
                self.settle_unclaimed_exchange(context, job_id)?;
                return Err(JournalError::Domain(code));
            }
            Err(error) => return Err(error),
        };
        if self.now()? >= deadline {
            // This branch alone knows the callback has not run after durable
            // dispatch preparation. Settle that known safe failure rather than
            // leaving an operation reserved until restart. A failed completion
            // commit poisons the runtime and preserves running recovery evidence.
            let result = self.journal.record_finished(
                &context.journal,
                job_id.as_str(),
                Completion::SafeFailure,
            );
            self.outcome(result)?;
            return Err(ErrorCode::LeaseExpired.into());
        }
        let completion = operation();
        let result = self
            .journal
            .record_finished(&context.journal, job_id.as_str(), completion);
        self.outcome(result)?;
        self.job(context, job_id)
    }

    /// Validation rejected before this turn claimed dispatch. Only a current,
    /// owned, unblocked running exchange with an untouched marker proves that
    /// no earlier callback could have run. Never settle identity uncertainty,
    /// foreign jobs, legacy jobs, or previously claimed dispatches this way.
    fn settle_unclaimed_exchange(
        &mut self,
        context: &AccessContext,
        job_id: &Id,
    ) -> Result<(), JournalError> {
        self.check_health()?;
        let result = (|| {
            let job = match owned_job(&self.journal.connection, &context.journal, job_id.as_str()) {
                Ok(job) => job,
                Err(JournalError::Domain(_)) => return Ok(()),
                Err(error) => return Err(error),
            };
            if job.state != JobState::Running || job.epoch != self.journal.epoch {
                return Ok(());
            }
            let unclaimed: bool = self.journal.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM exchange_requests AS exchange JOIN lease_jobs AS binding ON binding.job_id = exchange.job_id AND binding.lease_id = exchange.lease_id WHERE exchange.job_id = ?1 AND exchange.principal_id = ?2 AND exchange.device_id = ?3 AND exchange.dispatched = 0) AND NOT EXISTS(SELECT 1 FROM blocks WHERE group_id = ?4)",
                params![job.id.as_str(), context.journal.principal_id.as_str(), job.device_id.as_str(), job.group_id.as_str()],
                |row| row.get(0),
            )?;
            if !unclaimed {
                return Ok(());
            }
            self.journal
                .record_finished(&context.journal, job_id.as_str(), Completion::SafeFailure)
        })();
        self.outcome(result)
    }
}

fn read_spec(
    connection: &Connection,
    context: &AccessContext,
    job: &JobRecord,
) -> Result<ExchangeSpec, JournalError> {
    let spec = connection.query_row(
        "SELECT device_id, lease_id, test_profile_id, timeout_ms, idempotency_key FROM exchange_requests WHERE job_id = ?1 AND principal_id = ?2 AND EXISTS (SELECT 1 FROM lease_jobs WHERE job_id = exchange_requests.job_id AND lease_id = exchange_requests.lease_id)",
        params![job.id.as_str(), context.journal.principal_id.as_str()],
        |row| Ok(ExchangeSpec {
            device_id: super::super::read_id(row, 0)?,
            lease_id: super::super::read_id(row, 1)?,
            test_profile_id: super::super::read_id(row, 2)?,
            timeout_ms: row.get(3)?,
            idempotency_key: super::super::read_id(row, 4)?,
        }),
    ).optional()?.ok_or(ErrorCode::InvalidArgument)?;
    spec.validate()?;
    if spec.device_id != job.device_id {
        return Err(JournalError::Unavailable);
    }
    Ok(spec)
}
