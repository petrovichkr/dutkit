//! Local-administrator policy mechanism, not authentication or an MCP surface.
//!
//! The caller must obtain the UID from trusted peer credentials (not implemented
//! here), authorize every request, then recheck its grant immediately before
//! applying an operation. Neither an explicit UID nor a grant is a credential.

use std::{
    collections::BTreeSet,
    fmt,
    path::Path,
    sync::{Arc, RwLock},
};

use serde::Deserialize;

const MAX_BYTES: usize = 65_536;
const MAX_UIDS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatorPolicyError {
    Denied,
    Unreadable,
    Invalid,
    Unavailable,
    RevisionExhausted,
}

impl fmt::Display for OperatorPolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Denied => "operator authorization denied",
            Self::Unreadable => "operator policy cannot be read securely",
            Self::Invalid => "invalid operator policy",
            Self::Unavailable => "operator policy unavailable",
            Self::RevisionExhausted => "operator policy revision exhausted",
        })
    }
}

impl std::error::Error for OperatorPolicyError {}

struct State {
    revision: u64,
    allowed: Option<BTreeSet<u32>>,
}

/// Local-only write authority. Do not expose this handle to transport handlers.
pub struct OperatorPolicy {
    state: Arc<RwLock<State>>,
}

/// Read-only, dynamically current authorization handle.
#[derive(Clone)]
pub struct OperatorVerifier {
    state: Arc<RwLock<State>>,
}

/// Immutable process-local revision snapshot; deliberately not serializable.
pub struct OperatorGrant {
    state: Arc<RwLock<State>>,
    revision: u64,
    uid: u32,
}

macro_rules! redacted_debug {
    ($name:ident) => {
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($name)).finish_non_exhaustive()
            }
        }
    };
}
redacted_debug!(OperatorPolicy);
redacted_debug!(OperatorVerifier);
redacted_debug!(OperatorGrant);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    schema_version: u32,
    operator_uids: Vec<u32>,
}

impl Default for OperatorPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl OperatorPolicy {
    /// Starts disabled: no implicit root or service-UID privilege.
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(State {
                revision: 0,
                allowed: None,
            })),
        }
    }

    pub fn verifier(&self) -> OperatorVerifier {
        OperatorVerifier {
            state: Arc::clone(&self.state),
        }
    }

    /// Atomically replaces policy and invalidates every previous grant, including
    /// on invalid/unreadable input. A later valid reload recovers fresh authority.
    /// Poison and revision exhaustion permanently fail closed for this instance.
    pub fn reload(&self, path: &Path) -> Result<(), OperatorPolicyError> {
        let mut state = self
            .state
            .write()
            .map_err(|_| OperatorPolicyError::Unavailable)?;
        state.allowed = None;
        state.revision = state
            .revision
            .checked_add(1)
            .ok_or(OperatorPolicyError::RevisionExhausted)?;
        let bytes = crate::protected_file::read_private_file(path, MAX_BYTES)
            .map_err(|_| OperatorPolicyError::Unreadable)?;
        let policy: PolicyFile =
            serde_json::from_slice(&bytes).map_err(|_| OperatorPolicyError::Invalid)?;
        if policy.schema_version != 1 || policy.operator_uids.len() > MAX_UIDS {
            return Err(OperatorPolicyError::Invalid);
        }
        let count = policy.operator_uids.len();
        let allowed: BTreeSet<_> = policy.operator_uids.into_iter().collect();
        if allowed.len() != count {
            return Err(OperatorPolicyError::Invalid);
        }
        state.allowed = Some(allowed);
        Ok(())
    }
}

impl OperatorVerifier {
    /// The UID must come from a trusted local authentication boundary, never a
    /// client-supplied claim. Connections must obtain a fresh grant per request.
    pub fn authorize(&self, uid: u32) -> Result<OperatorGrant, OperatorPolicyError> {
        let state = self
            .state
            .read()
            .map_err(|_| OperatorPolicyError::Unavailable)?;
        if !state
            .allowed
            .as_ref()
            .is_some_and(|allowed| allowed.contains(&uid))
        {
            return Err(OperatorPolicyError::Denied);
        }
        Ok(OperatorGrant {
            state: Arc::clone(&self.state),
            revision: state.revision,
            uid,
        })
    }

    /// Holds the read lock from the exact-generation check through synchronous
    /// application. The callback must apply synchronously, not return deferred
    /// work or reenter this policy; attempting reload inside it would deadlock.
    pub fn with_authorized<T>(
        &self,
        grant: &OperatorGrant,
        apply: impl FnOnce() -> T,
    ) -> Result<T, OperatorPolicyError> {
        if !Arc::ptr_eq(&self.state, &grant.state) {
            return Err(OperatorPolicyError::Denied);
        }
        let state = self
            .state
            .read()
            .map_err(|_| OperatorPolicyError::Unavailable)?;
        if state.revision != grant.revision
            || !state
                .allowed
                .as_ref()
                .is_some_and(|allowed| allowed.contains(&grant.uid))
        {
            return Err(OperatorPolicyError::Denied);
        }
        let result = apply();
        drop(state);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synchronous_apply_holds_read_lock() {
        let policy = OperatorPolicy::new();
        policy.state.write().unwrap().allowed = Some(BTreeSet::from([42]));
        let verifier = policy.verifier();
        let grant = verifier.authorize(42).unwrap();
        verifier
            .with_authorized(&grant, || {
                assert!(matches!(
                    policy.state.try_write(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
            })
            .unwrap();
        assert!(policy.state.try_write().is_ok());
    }

    #[test]
    fn poisoned_policy_denies_reads_and_reload() {
        let policy = OperatorPolicy::new();
        policy.state.write().unwrap().allowed = Some(BTreeSet::from([42]));
        let verifier = policy.verifier();
        let grant = verifier.authorize(42).unwrap();
        let _ = std::panic::catch_unwind(|| {
            let _guard = policy.state.write().unwrap();
            panic!("deterministic policy writer fault");
        });
        assert!(matches!(
            policy.verifier().authorize(0),
            Err(OperatorPolicyError::Unavailable)
        ));
        assert_eq!(
            verifier.with_authorized(&grant, || ()),
            Err(OperatorPolicyError::Unavailable)
        );
        assert_eq!(
            policy.reload(Path::new("unused")),
            Err(OperatorPolicyError::Unavailable)
        );
    }

    #[test]
    fn exhausted_revision_disables_grants_without_wrapping() {
        let policy = OperatorPolicy::new();
        {
            let mut state = policy.state.write().unwrap();
            state.revision = u64::MAX;
            state.allowed = Some(BTreeSet::from([42]));
        }
        let verifier = policy.verifier();
        let grant = verifier.authorize(42).unwrap();
        for _ in 0..2 {
            assert_eq!(
                policy.reload(Path::new("unused")),
                Err(OperatorPolicyError::RevisionExhausted)
            );
            assert!(verifier.authorize(42).is_err());
            assert!(verifier.with_authorized(&grant, || ()).is_err());
        }
    }
}
