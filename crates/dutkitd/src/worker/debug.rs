//! Read-only explicit mock state. No device, process, socket or service probing.
use super::{MockDebugService, WorkerError, dispatch::State};
use dutkit_core::{
    clock::Clock,
    gateway::{AccessContext, Availability},
    storage::JournalError,
};
use dutkit_protocol::{
    DebugBackend, DebugServiceState, DebugStatusOutput, DeviceAvailability, ErrorCode, Id,
};

impl<C: Clock> State<C> {
    pub(super) fn set_debug_service(
        &mut self,
        device: &Id,
        service: Option<MockDebugService>,
    ) -> Result<(), WorkerError> {
        let entry = self
            .entries
            .get_mut(device.as_str())
            .ok_or(JournalError::Domain(ErrorCode::NotFound))?;
        if !entry.debug_probe {
            return Err(JournalError::Domain(ErrorCode::InvalidArgument).into());
        }
        entry.debug_service = service;
        entry.debug_service_identity = Some(entry.identity.clone());
        Ok(())
    }

    pub(super) fn debug_status(
        &mut self,
        context: &AccessContext,
        device: &Id,
    ) -> Result<DebugStatusOutput, WorkerError> {
        self.refresh()?;
        let availability = self.core.debug_status(context, device)?;
        let service = self
            .entries
            .get(device.as_str())
            .and_then(|entry| entry.debug_service);
        let identity_matches = self
            .entries
            .get(device.as_str())
            .is_some_and(|entry| entry.debug_service_identity.as_ref() == Some(&entry.identity));
        let service_state = match (availability, service) {
            (_, None) => DebugServiceState::NotConfigured,
            (_, Some(_)) if !identity_matches => DebugServiceState::Unknown,
            (Availability::Ready, Some(MockDebugService { running: true })) => {
                DebugServiceState::Running
            }
            (Availability::Ready, Some(MockDebugService { running: false })) => {
                DebugServiceState::Stopped
            }
            _ => DebugServiceState::Unknown,
        };
        Ok(DebugStatusOutput {
            device_id: device.clone(),
            backend: DebugBackend::Mock,
            probe_availability: match availability {
                Availability::Ready => DeviceAvailability::Ready,
                Availability::Offline => DeviceAvailability::Offline,
                Availability::Faulted => DeviceAvailability::Faulted,
            },
            service_state,
        })
    }
}
