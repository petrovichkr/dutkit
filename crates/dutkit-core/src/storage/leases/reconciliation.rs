use super::GatewayCore;
use crate::{
    clock::Clock,
    storage::{
        BlockRecord, JournalError, LocalOperatorConfirmation, MockStopEvidence, ReconciliationPlan,
    },
};
use dutkit_protocol::{ErrorCode, Id};

impl<C: Clock> GatewayCore<C> {
    /// Trusted local-control inspection only, not client policy or authorization.
    /// A plan is immutable and grants neither permission to dispatch nor unlock.
    pub fn plan_reconciliation(
        &mut self,
        group_id: &str,
    ) -> Result<ReconciliationPlan, JournalError> {
        self.now()?;
        let result = self.journal.plan_reconciliation(group_id);
        self.outcome(result)
    }

    /// Configured physical-group membership for trusted local mock inspection.
    /// Missing fixtures are not removed from this list. Revalidate the snapshot
    /// before inspection; final application also checks runtime scope/revision.
    pub fn reconciliation_members(
        &mut self,
        plan: &ReconciliationPlan,
    ) -> Result<Vec<Id>, JournalError> {
        self.now()?;
        let result = (|| {
            let current = self
                .journal
                .plan_reconciliation(plan.block().group_id.as_str())?;
            if current.epoch() != plan.epoch() || current.block() != plan.block() {
                return Err(ErrorCode::OutcomeUnknown.into());
            }
            Ok(self
                .journal
                .catalog
                .group(plan.block().group_id.as_str())?
                .members()
                .to_vec())
        })();
        self.outcome(result)
    }

    /// Local-only bookkeeping application after authenticated orchestration has
    /// obtained explicit operator confirmation and actual mock-stop evidence.
    /// Storage/clock failure poisons core exactly like other durable transitions.
    /// This does not claim that a Unix operator socket or authentication exists.
    pub fn apply_reconciliation(
        &mut self,
        plan: &ReconciliationPlan,
        confirmation: LocalOperatorConfirmation,
        evidence: MockStopEvidence,
    ) -> Result<BlockRecord, JournalError> {
        self.now()?;
        let result = self
            .journal
            .apply_reconciliation(plan, confirmation, evidence);
        self.outcome(result)
    }
}
