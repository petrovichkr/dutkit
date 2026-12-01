//! Serialized policy/lease/journal/dispatch boundary. Hardware ownership stays
//! in the daemon; only trusted synchronous read callbacks may enter this core.
pub use crate::storage::leases::{
    AccessContext, Availability, DeviceView, GatewayCore, LeaseAuditAction, LeaseAuditEvent,
    LeaseGrant, LeaseMember, LeaseState,
};
