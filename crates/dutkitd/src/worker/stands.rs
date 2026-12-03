use super::{WorkerError, dispatch::State};
use dutkit_core::{
    clock::Clock,
    gateway::{AccessContext, Availability},
    storage::JournalError,
};
use dutkit_protocol::{ErrorCode, StandInterfaceOutput, StandOutput, StandStatus};
use std::collections::HashMap;

impl<C: Clock> State<C> {
    pub(super) fn list_stands(
        &mut self,
        context: &AccessContext,
    ) -> Result<Vec<StandOutput>, WorkerError> {
        if self.stand_members.is_empty() {
            return Err(JournalError::Domain(ErrorCode::InvalidArgument).into());
        }
        // The authorized core inventory samples one clock tick and projects
        // each member's stand-wide lease and block state. Combine those
        // observations with the immutable stand composition from startup.
        let mut devices: HashMap<_, _> = self
            .core
            .list_devices(context, None)?
            .into_iter()
            .map(|device| (device.device_id.clone(), device))
            .collect();
        self.stand_members
            .iter()
            .map(|(stand_id, members)| {
                let views = members
                    .iter()
                    .map(|id| devices.remove(id).ok_or(JournalError::Unavailable))
                    .collect::<Result<Vec<_>, _>>()?;
                let state = if views.iter().any(|device| device.reconciliation_required) {
                    StandStatus::RecoveryRequired
                } else if views.iter().any(|device| device.leased || device.executing) {
                    StandStatus::Busy
                } else if views
                    .iter()
                    .any(|device| device.availability != Availability::Ready)
                {
                    StandStatus::Offline
                } else {
                    StandStatus::Available
                };
                Ok(StandOutput {
                    stand_id: stand_id.clone(),
                    state,
                    interfaces: views
                        .into_iter()
                        .map(|device| StandInterfaceOutput {
                            device_id: device.device_id,
                            kind: device.kind,
                            capabilities: device.capabilities,
                        })
                        .collect(),
                })
            })
            .collect()
    }
}
