//! Trusted local control only. No method is added to MockClient, no boolean or
//! evidence is accepted from a remote caller, and no operator authentication or
//! Unix socket is implemented here. Future orchestration must authorize the local
//! peer and obtain explicit confirmation of the displayed immutable plan.

use super::{Command, MockControl, WorkerError, dispatch::State};
#[cfg(target_os = "linux")]
use crate::operator_socket::OperatorApply;
use dutkit_core::{
    clock::Clock,
    storage::{
        BlockRecord, JournalContext, LocalOperatorConfirmation, MockStopEvidence, MockStopOutcome,
        ReconciliationPlan,
    },
};
use dutkit_protocol::Id;

impl MockControl {
    #[cfg(target_os = "linux")]
    pub(crate) async fn confirm_operator_reconciliation(
        &self,
        request: OperatorApply,
    ) -> Result<BlockRecord, WorkerError> {
        self.endpoint
            .call(|reply| Command::ConfirmOperatorReconciliation(request, reply))
            .await
    }
    /// Prepare a snapshot for display and subsequent explicit local confirmation.
    pub async fn prepare_reconciliation(
        &self,
        group_id: Id,
    ) -> Result<ReconciliationPlan, WorkerError> {
        self.endpoint
            .call(|reply| Command::PrepareReconciliation(group_id, reply))
            .await
    }

    /// Caller asserts explicit local confirmation of this exact plan. Context
    /// comes from trusted local orchestration, not client-supplied owner fields.
    /// Adapter evidence is generated inside the serialized worker, never supplied
    /// by the caller. A dropped reply does not authorize replay or another I/O.
    pub async fn confirm_reconciliation(
        &self,
        plan: ReconciliationPlan,
        context: JournalContext,
    ) -> Result<BlockRecord, WorkerError> {
        self.endpoint
            .call(|reply| Command::ConfirmReconciliation(plan, context, reply))
            .await
    }
}

impl<C: Clock> State<C> {
    #[cfg(target_os = "linux")]
    pub(super) fn confirm_operator_reconciliation(
        &mut self,
        request: OperatorApply,
    ) -> Result<BlockRecord, WorkerError> {
        // Filesystem reload and authorization are on the serialized worker, not
        // merely before admission. No queued request retains revoked permission.
        request.apply(|plan, context| self.confirm_reconciliation(plan, context))
    }
    pub(super) fn prepare_reconciliation(
        &mut self,
        group_id: &Id,
    ) -> Result<ReconciliationPlan, WorkerError> {
        self.core
            .plan_reconciliation(group_id.as_str())
            .map_err(Into::into)
    }

    pub(super) fn confirm_reconciliation(
        &mut self,
        plan: ReconciliationPlan,
        context: JournalContext,
    ) -> Result<BlockRecord, WorkerError> {
        let members = self.core.reconciliation_members(&plan)?;
        // One synchronous worker turn: no command, await, dispatch or fault
        // mutation can interleave all-member inspection and durable application.
        self.confirm_group_stopped(&members)?;
        let evidence =
            MockStopEvidence::from_local_mock_stop(&plan, MockStopOutcome::ConfirmedStopped)?;
        let confirmation = LocalOperatorConfirmation::confirm(&plan, context);
        self.core
            .apply_reconciliation(&plan, confirmation, evidence)
            .map_err(Into::into)
    }
}
