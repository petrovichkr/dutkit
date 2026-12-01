//! Serialized, daemon-owned policy/lease/journal boundary. No transport or I/O.
pub use crate::storage::leases::{
    AccessContext, GatewayCore, LeaseAuditAction, LeaseAuditEvent, LeaseGrant, LeaseMember,
    LeaseState,
};
