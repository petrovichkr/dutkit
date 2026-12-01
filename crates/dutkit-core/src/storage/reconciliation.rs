//! Internal bookkeeping for the approved local-only mock reconciliation flow.
//!
//! These types deliberately have no serde/transport representation. Their public
//! constructors are a TRUSTED IN-PROCESS boundary, just like `Completion`: they
//! do not authenticate an operator or independently observe a stopped adapter.
//! The daemon's serialized local-control path must authorize Unix peer credentials,
//! present the exact plan for explicit operator confirmation, and actually stop /
//! inspect every mock adapter in the group before creating the evidence. Never
//! construct evidence from an HTTP/MCP field, a remote boolean, TTL, or readiness.
//! No command or adapter dispatch may interleave that check and application.

use super::{
    AuditAction, BlockRecord, JournalContext, JournalError, SafetyJournal, audit, read_job,
};
use dutkit_protocol::ErrorCode;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use std::{sync::Arc, time::Instant};

/// Immutable snapshot of one block in one runtime. Not a credential or I/O permit.
#[derive(Debug, Clone)]
pub struct ReconciliationPlan {
    scope: Arc<()>,
    epoch: u64,
    block: BlockRecord,
}

impl ReconciliationPlan {
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn block(&self) -> &BlockRecord {
        &self.block
    }

    fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.scope, &other.scope)
            && self.epoch == other.epoch
            && self.block == other.block
    }
}

/// Assertion of explicit confirmation of the displayed plan by an already
/// authorized local operator. The context must come from local authentication,
/// not request owner fields. The request ID is the approval/audit reference.
pub struct LocalOperatorConfirmation {
    plan: ReconciliationPlan,
    context: JournalContext,
}

impl LocalOperatorConfirmation {
    pub fn confirm(plan: &ReconciliationPlan, context: JournalContext) -> Self {
        Self {
            plan: plan.clone(),
            context,
        }
    }
}

/// Result of a trusted local mock stop/inspection, not remote request input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockStopOutcome {
    ConfirmedStopped,
    Failed,
    Uncertain,
}

/// Immutable attestation bound to the exact plan. Successful construction says
/// only that trusted orchestration asserted a successful local mock stop; storage
/// itself cannot prove physical quiescence. Not suitable for real hardware.
#[derive(Debug)]
pub struct MockStopEvidence {
    plan: ReconciliationPlan,
}

impl MockStopEvidence {
    pub fn from_local_mock_stop(
        plan: &ReconciliationPlan,
        outcome: MockStopOutcome,
    ) -> Result<Self, JournalError> {
        match outcome {
            MockStopOutcome::ConfirmedStopped => Ok(Self { plan: plan.clone() }),
            MockStopOutcome::Failed | MockStopOutcome::Uncertain => {
                Err(ErrorCode::OutcomeUnknown.into())
            }
        }
    }
}

impl SafetyJournal {
    /// Inspect only; does not unlock, stop work, or grant operator authority.
    pub fn plan_reconciliation(&self, group_id: &str) -> Result<ReconciliationPlan, JournalError> {
        let block = self.blocked_group(group_id)?.ok_or(ErrorCode::NotFound)?;
        Ok(ReconciliationPlan {
            scope: self.reconciliation_scope.clone(),
            epoch: self.epoch,
            block,
        })
    }

    /// Apply a local-only mock reconciliation, atomically with a recovery audit.
    /// This low-level API is not policy/authentication and must never be exposed
    /// to remote handlers. Both assertions must refer to the same immutable plan.
    /// Every queued/running job in the physical group forbids removal, regardless
    /// of its lease or epoch. Unknown job history is deliberately NOT rewritten.
    ///
    /// Schema 2's `recovered` audit action is reused: a non-null principal/request
    /// identifies explicit local recovery (startup recovery has neither). Its
    /// job/group identify the removed block's anchor; result remains unknown,
    /// because releasing the reservation does not establish an old job's result.
    /// The returned block gives the applied revision; no schema migration occurs.
    pub fn apply_reconciliation(
        &mut self,
        plan: &ReconciliationPlan,
        confirmation: LocalOperatorConfirmation,
        evidence: MockStopEvidence,
    ) -> Result<BlockRecord, JournalError> {
        let started = Instant::now();
        if !Arc::ptr_eq(&self.reconciliation_scope, &plan.scope)
            || self.epoch != plan.epoch
            || !plan.matches(&confirmation.plan)
            || !plan.matches(&evidence.plan)
        {
            return Err(ErrorCode::OutcomeUnknown.into());
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE group_id = ?1 AND state IN ('queued', 'running'))",
            [plan.block.group_id.as_str()],
            |row| row.get(0),
        )?;
        if active {
            return Err(ErrorCode::Busy.into());
        }
        let removed = tx.execute(
            "DELETE FROM blocks WHERE group_id = ?1 AND revision = ?2 AND job_id = ?3 AND reason = ?4",
            params![plan.block.group_id.as_str(), plan.block.revision, plan.block.job_id.as_str(), plan.block.reason.as_str()],
        )?;
        if removed != 1 {
            return Err(ErrorCode::OutcomeUnknown.into());
        }
        let job = tx
            .query_row(
                "SELECT id, epoch, owner_id, device_id, group_id, state FROM jobs WHERE id = ?1 AND group_id = ?2 AND state = 'outcome_unknown'",
                params![plan.block.job_id.as_str(), plan.block.group_id.as_str()],
                read_job,
            )
            .optional()?
            .ok_or(ErrorCode::OutcomeUnknown)?;
        audit(
            &tx,
            self.epoch,
            Some(&confirmation.context),
            &job,
            AuditAction::Recovered,
            started,
        )?;
        tx.commit()?;
        Ok(plan.block.clone())
    }
}
