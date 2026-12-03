//! Immutable approved definitions and process-local observations.
//! No lease, job, cleanup or reconciliation state is inferred from availability.

use crate::config::{Config, DeviceConfig, StandConfig};
use dutkit_protocol::{Capability, DeviceKind, ErrorCode, Id};
use std::{collections::BTreeMap, fmt};

#[derive(Debug)]
pub struct DeviceDefinition {
    configuration: DeviceConfig,
}

impl DeviceDefinition {
    pub fn id(&self) -> &Id {
        self.configuration.id()
    }

    pub fn group_id(&self) -> &Id {
        self.configuration.group_id()
    }

    pub fn kind(&self) -> DeviceKind {
        self.configuration.kind()
    }

    pub fn capabilities(&self) -> &[Capability] {
        self.configuration.permissions()
    }

    /// Internal approved selectors/settings. Not a public inventory DTO.
    pub fn configuration(&self) -> &DeviceConfig {
        &self.configuration
    }
}

#[derive(Debug)]
pub struct ResourceGroup {
    id: Id,
    members: Vec<Id>,
}

impl ResourceGroup {
    pub fn id(&self) -> &Id {
        &self.id
    }

    pub fn members(&self) -> &[Id] {
        &self.members
    }
}

/// Static composition of a named stand, including every device of every group.
#[derive(Debug)]
pub struct StandDefinition {
    configuration: StandConfig,
    members: Vec<Id>,
}

impl StandDefinition {
    pub fn id(&self) -> &Id {
        &self.configuration.id
    }

    pub fn group_ids(&self) -> &[Id] {
        &self.configuration.physical_resource_groups
    }

    pub fn members(&self) -> &[Id] {
        &self.members
    }

    pub fn uart_stream_principals(&self) -> &[Id] {
        &self.configuration.uart_stream_principals
    }
}

/// Built only from a validated config; deterministic order and no mutable access.
/// Holding a catalog never activates hardware or grants permissions to a client.
#[derive(Debug)]
pub struct DeviceCatalog {
    devices: BTreeMap<String, DeviceDefinition>,
    groups: BTreeMap<String, ResourceGroup>,
    stands: BTreeMap<String, StandDefinition>,
    stands_by_group: BTreeMap<String, Id>,
}

impl DeviceCatalog {
    pub fn from_config(config: &Config) -> Self {
        let devices: BTreeMap<_, _> = config
            .devices()
            .iter()
            .map(|device| {
                (
                    device.id().as_str().to_owned(),
                    DeviceDefinition {
                        configuration: device.clone(),
                    },
                )
            })
            .collect();
        let mut groups = BTreeMap::<String, ResourceGroup>::new();
        for definition in devices.values() {
            groups
                .entry(definition.group_id().as_str().to_owned())
                .or_insert_with(|| ResourceGroup {
                    id: definition.group_id().clone(),
                    members: Vec::new(),
                })
                .members
                .push(definition.id().clone());
        }
        let mut stands = BTreeMap::new();
        let mut stands_by_group = BTreeMap::new();
        for stand in config.stands() {
            let mut configuration = stand.clone();
            configuration
                .physical_resource_groups
                .sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
            let mut members = Vec::new();
            for group_id in &configuration.physical_resource_groups {
                stands_by_group.insert(group_id.as_str().to_owned(), stand.id.clone());
                // Config validation guarantees that every listed group exists.
                members.extend_from_slice(groups[group_id.as_str()].members());
            }
            members.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
            stands.insert(
                stand.id.as_str().to_owned(),
                StandDefinition {
                    configuration,
                    members,
                },
            );
        }
        Self {
            devices,
            groups,
            stands,
            stands_by_group,
        }
    }

    pub fn device(&self, id: &str) -> Result<&DeviceDefinition, ErrorCode> {
        self.devices.get(id).ok_or(ErrorCode::NotFound)
    }

    pub fn group(&self, id: &str) -> Result<&ResourceGroup, ErrorCode> {
        self.groups.get(id).ok_or(ErrorCode::NotFound)
    }

    pub fn stand(&self, id: &str) -> Result<&StandDefinition, ErrorCode> {
        self.stands.get(id).ok_or(ErrorCode::NotFound)
    }

    pub fn stand_for_group(&self, group_id: &str) -> Result<&StandDefinition, ErrorCode> {
        let stand_id = self
            .stands_by_group
            .get(group_id)
            .ok_or(ErrorCode::NotFound)?;
        self.stand(stand_id.as_str())
    }

    pub fn stand_for_device(&self, device_id: &str) -> Result<&StandDefinition, ErrorCode> {
        self.stand_for_group(self.device(device_id)?.group_id().as_str())
    }

    /// Checks configured capability and stand allowlist only. Callers must also
    /// enforce the current credential role and active lease/snapshot.
    pub fn uart_stream_configured(&self, stand_id: &str, device_id: &str, principal: &Id) -> bool {
        let Ok(device) = self.device(device_id) else {
            return false;
        };
        device.capabilities().contains(&Capability::UartStream)
            && self
                .stand_for_group(device.group_id().as_str())
                .is_ok_and(|stand| {
                    stand.id().as_str() == stand_id
                        && stand.uart_stream_principals().contains(principal)
                })
    }

    pub fn devices(&self) -> impl ExactSizeIterator<Item = &DeviceDefinition> {
        self.devices.values()
    }

    pub fn groups(&self) -> impl ExactSizeIterator<Item = &ResourceGroup> {
        self.groups.values()
    }

    pub fn stands(&self) -> impl ExactSizeIterator<Item = &StandDefinition> {
        self.stands.values()
    }
}

/// An adapter's opaque comparison identity, not a credential or public DTO.
/// A real backend must derive it from a complete, unambiguous selector match.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceIdentity(String);

impl TryFrom<String> for DeviceIdentity {
    type Error = ErrorCode;

    fn try_from(identity: String) -> Result<Self, Self::Error> {
        if identity.trim().is_empty()
            || identity.len() > 1024
            || identity.chars().any(char::is_control)
        {
            return Err(ErrorCode::InvalidArgument);
        }
        Ok(Self(identity))
    }
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceIdentity([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ObservationState {
    #[default]
    Offline,
    Ready {
        identity: DeviceIdentity,
    },
    Faulted,
}

/// Observation revisions are process-local, not lease epochs or restart tokens.
/// B1 must bind them to device/group membership and a durable startup epoch.
#[derive(Debug, Clone)]
pub struct DeviceObservation {
    state: ObservationState,
    generation: Option<u64>,
}

impl Default for DeviceObservation {
    fn default() -> Self {
        Self {
            state: ObservationState::Offline,
            generation: Some(0),
        }
    }
}

impl DeviceObservation {
    pub fn state(&self) -> &ObservationState {
        &self.state
    }

    /// None means revision exhaustion: fail closed until the owner replaces it
    /// through a future explicit recovery path, never by polling ready again.
    pub fn generation(&self) -> Option<u64> {
        self.generation
    }

    /// Returns whether availability/identity changed. Repeated polls are stable.
    /// This does not clear operation uncertainty or authorize device I/O.
    pub fn update(&mut self, state: ObservationState) -> Result<bool, ErrorCode> {
        let current = self.generation.ok_or(ErrorCode::OutcomeUnknown)?;
        if self.state == state {
            return Ok(false);
        }
        let Some(next) = current.checked_add(1) else {
            self.generation = None;
            self.state = ObservationState::Faulted;
            return Err(ErrorCode::OutcomeUnknown);
        };
        self.state = state;
        self.generation = Some(next);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_generation_is_permanently_faulted_without_wraparound() {
        let mut observation = DeviceObservation {
            state: ObservationState::Offline,
            generation: Some(u64::MAX),
        };
        let ready = ObservationState::Ready {
            identity: DeviceIdentity::try_from("mock-identity".to_owned()).unwrap(),
        };
        assert_eq!(
            observation.update(ready.clone()),
            Err(ErrorCode::OutcomeUnknown)
        );
        assert_eq!(observation.generation(), None);
        assert_eq!(observation.state(), &ObservationState::Faulted);
        for state in [ready, ObservationState::Offline, ObservationState::Faulted] {
            assert_eq!(observation.update(state), Err(ErrorCode::OutcomeUnknown));
            assert_eq!(observation.state(), &ObservationState::Faulted);
        }
    }
}
