//! Trusted local control only. The operator socket authenticates the Unix peer
//! and obtains exact approval; the serialized worker supplies stop evidence.

use super::{Command, MockControl, WorkerError, dispatch::State};
#[cfg(target_os = "linux")]
use crate::operator_socket::{OperatorApply, OperatorPlan};
#[cfg(target_os = "linux")]
use dutkit_core::storage::{JournalError, StandReconciliationPlan};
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
    ) -> Result<(), WorkerError> {
        self.endpoint
            .call(|reply| Command::ConfirmOperatorReconciliation(request, reply))
            .await
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn prepare_stand_reconciliation(
        &self,
        stand_id: Id,
    ) -> Result<StandReconciliationPlan, WorkerError> {
        self.endpoint
            .call(|reply| Command::PrepareStandReconciliation(stand_id, reply))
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
    ) -> Result<(), WorkerError> {
        // Filesystem reload and authorization are on the serialized worker, not
        // merely before admission. No queued request retains revoked permission.
        request.apply(|plan, context| match plan {
            OperatorPlan::Group(plan) => self.confirm_reconciliation(plan, context).map(|_| ()),
            OperatorPlan::Stand(plan) => self.confirm_stand_reconciliation(&plan, &context),
        })
    }

    #[cfg(target_os = "linux")]
    pub(super) fn prepare_stand_reconciliation(
        &mut self,
        stand_id: &Id,
    ) -> Result<StandReconciliationPlan, WorkerError> {
        self.refresh()?;
        Ok(self.core.plan_stand_reconciliation(stand_id)?)
    }

    #[cfg(target_os = "linux")]
    fn confirm_stand_reconciliation(
        &mut self,
        plan: &StandReconciliationPlan,
        context: &JournalContext,
    ) -> Result<(), WorkerError> {
        let members: Vec<_> = plan.members().cloned().collect();
        if self.uart.has_stream_for(&members)
            || self
                .pending_exchanges
                .iter()
                .any(|pending| members.contains(&pending.job.device_id))
        {
            return Err(JournalError::Domain(dutkit_protocol::ErrorCode::Busy).into());
        }
        self.refresh()?;
        // Virtual UART has no detached work. The worker's live-stream map
        // owns every endpoint and send gate; adapter inspection also rejects
        // unobserved, mismatched or faulted fixtures across the entire stand.
        self.confirm_group_stopped(&members)?;
        Ok(self
            .core
            .apply_stand_reconciliation(plan, context, &members)?)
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
