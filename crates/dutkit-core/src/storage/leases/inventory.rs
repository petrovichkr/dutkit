//! Internal inventory projection. Deliberately excludes selectors, physical
//! identities, payloads, principals and lease/job identifiers.
use super::{AccessContext, GatewayCore, stand::capability_visible};
use crate::{
    clock::Clock,
    policy::{Action, authorize},
    resources::ObservationState,
    storage::{JournalError, stands},
};
use dutkit_protocol::{Capability, DeviceKind, Id};
use rusqlite::params;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Offline,
    Ready,
    Faulted,
}

/// Separate dimensions, not an assertion that `Ready` means safe to acquire.
/// This is not yet a versioned transport DTO or a source of authorization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceView {
    pub device_id: Id,
    pub group_id: Id,
    pub kind: DeviceKind,
    pub capabilities: Vec<Capability>,
    pub availability: Availability,
    pub leased: bool,
    pub executing: bool,
    pub reconciliation_required: bool,
}

impl<C: Clock> GatewayCore<C> {
    /// Dedicated status authorization; inventory permission is not enough.
    /// The caller refreshes trusted observations immediately before this call.
    /// This read-only projection neither acquires a lease nor queues a job.
    pub fn debug_status(
        &mut self,
        context: &AccessContext,
        device_id: &Id,
    ) -> Result<Availability, JournalError> {
        self.now()?;
        let result = (|| {
            let definition = self.journal.catalog.device(device_id.as_str())?;
            authorize(
                context.role,
                Action::DebugStatus,
                definition.kind(),
                definition.capabilities(),
            )?;
            let observation = self
                .observations
                .get(device_id.as_str())
                .ok_or(JournalError::Unavailable)?;
            Ok(match observation.state() {
                ObservationState::Offline => Availability::Offline,
                ObservationState::Ready { .. } => Availability::Ready,
                ObservationState::Faulted => Availability::Faulted,
            })
        })();
        self.outcome(result)
    }

    pub fn list_devices(
        &mut self,
        context: &AccessContext,
        kind: Option<DeviceKind>,
    ) -> Result<Vec<DeviceView>, JournalError> {
        let now = self.now()?;
        let result = self
            .journal
            .catalog
            .devices()
            .filter(|definition| kind.is_none_or(|kind| definition.kind() == kind))
            .map(|definition| self.inventory_view(context, definition.id(), now))
            .collect();
        self.outcome(result)
    }

    pub fn get_device(
        &mut self,
        context: &AccessContext,
        device_id: &Id,
    ) -> Result<DeviceView, JournalError> {
        let now = self.now()?;
        let result = self.inventory_view(context, device_id, now);
        self.outcome(result)
    }

    fn inventory_view(
        &self,
        context: &AccessContext,
        device_id: &Id,
        now: i64,
    ) -> Result<DeviceView, JournalError> {
        let definition = self.journal.catalog.device(device_id.as_str())?;
        authorize(
            context.role,
            Action::Inventory,
            definition.kind(),
            definition.capabilities(),
        )?;
        let observation = self
            .observations
            .get(device_id.as_str())
            .ok_or(JournalError::Unavailable)?;
        let availability = match observation.state() {
            ObservationState::Offline => Availability::Offline,
            ObservationState::Ready { .. } => Availability::Ready,
            ObservationState::Faulted => Availability::Faulted,
        };
        let group = definition.group_id().as_str();
        // Read-only TTL projection: do not retire leases or emit audit events
        // merely because an observer asks for inventory.
        let connection = &self.journal.connection;
        let (leased, reconciliation_required) = if self.journal.stand_mode {
            let stand: String = connection.query_row(
                "SELECT stand_id FROM stand_groups WHERE group_id = ?1",
                [group],
                |row| row.get(0),
            )?;
            let leased = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM stand_leases AS lease WHERE stand_id = ?1
                    AND (state IN ('revoking', 'recovery_required')
                        OR (state = 'active' AND epoch = ?2 AND (deadline_ns > ?3 OR EXISTS (
                            SELECT 1 FROM stand_channels
                            WHERE lease_id = lease.id AND state <> 'stopped'
                        )))))",
                params![stand, self.journal.epoch, now],
                |row| row.get(0),
            )?;
            (leased, stands::is_blocked(connection, &stand)?)
        } else {
            let leased = connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM leases WHERE group_id = ?1 AND state = 'active' AND epoch = ?2 AND deadline_ns > ?3)",
                params![group, self.journal.epoch, now],
                |row| row.get(0),
            )?;
            (leased, self.journal.blocked_group(group)?.is_some())
        };
        let job_executing: bool = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM jobs WHERE group_id = ?1 AND state IN ('queued', 'running'))",
            [group],
            |row| row.get(0),
        )?;
        let executing = job_executing
            || (self.journal.stand_mode
                && connection.query_row(
                    "SELECT EXISTS(SELECT 1 FROM stand_channels
                     WHERE group_id = ?1 AND state IN ('opening', 'open', 'closing'))",
                    [group],
                    |row| row.get::<_, bool>(0),
                )?);
        let mut capabilities = definition.capabilities().to_vec();
        if self.journal.stand_mode {
            let stand = self.journal.catalog.stand_for_group(group)?;
            capabilities.retain(|capability| {
                capability_visible(
                    &self.journal.catalog,
                    context,
                    stand.id(),
                    device_id,
                    *capability,
                )
            });
        }
        Ok(DeviceView {
            device_id: definition.id().clone(),
            group_id: definition.group_id().clone(),
            kind: definition.kind(),
            capabilities,
            availability,
            leased,
            executing,
            reconciliation_required,
        })
    }
}
