use dutkit_protocol::{Capability, DeviceKind, ErrorCode};

/// Supplied by trusted authentication code, never deserialized from tool input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Observer,
    Tester,
    Operator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Inventory,
    Acquire,
    ReadLogs,
    TestExchange,
    DebugStatus,
}

/// Role/capability check only. This is NOT a lease, identity, or local-peer check.
pub fn authorize(
    role: Role,
    action: Action,
    kind: DeviceKind,
    configured: &[Capability],
) -> Result<(), ErrorCode> {
    let required = match action {
        Action::Inventory => return Ok(()),
        Action::Acquire => {
            return if role == Role::Tester && configured.iter().any(|c| c.supports(kind)) {
                Ok(())
            } else {
                Err(ErrorCode::Forbidden)
            };
        }
        Action::DebugStatus => Capability::Status,
        Action::ReadLogs => Capability::ReadLogs,
        Action::TestExchange => Capability::ApprovedTestExchange,
    };
    let role_allowed = action == Action::DebugStatus || role == Role::Tester;
    if role_allowed && required.supports(kind) && configured.contains(&required) {
        Ok(())
    } else {
        Err(ErrorCode::Forbidden)
    }
}
