//! Serialized policy/lease/journal/dispatch boundary. Hardware ownership stays
//! in the daemon; only trusted synchronous adapter callbacks may enter this core.
pub use crate::storage::leases::{
    AccessContext, Availability, DeviceView, ExchangeGrant, ExchangeSpec, GatewayCore,
    LeaseAuditAction, LeaseAuditEvent, LeaseGrant, LeaseMember, LeaseState,
};
