//! Internal, process-local authentication seam, not a provisioning or token format.
//!
//! Only trusted local orchestration owns `CredentialAuthority`. Trusted client
//! construction binds an opaque `Credential` to an `Authenticator`; future
//! handlers receive only the bound worker client, not those building blocks.
//! Each issued credential has an independent role and generation.
//! Role changes invalidate all already queued tickets for that credential.
//! Rust visibility supports daemon composition only; none of these types promises
//! a stable public provisioning API, wire representation, or storage format.
use dutkit_core::{gateway::AccessContext, policy::Role};
use dutkit_protocol::Id;
use std::sync::{
    Arc, RwLock, RwLockReadGuard, RwLockWriteGuard,
    atomic::{AtomicBool, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    Unauthorized,
    Unavailable,
}

/// Trusted control surface. Never give this to a transport handler.
pub struct CredentialAuthority(Arc<Shared>);

/// Client surface: captures tickets but cannot create or mutate credentials.
#[derive(Clone)]
pub struct Authenticator(Arc<Shared>);

/// Opaque local capability; not bytes, a bearer token, or serializable input.
#[derive(Clone)]
pub struct Credential {
    authority: Arc<Shared>,
    key: Arc<()>,
}

/// Queue this instead of an AccessContext. No principal/role snapshot is trusted.
#[derive(Clone)]
pub struct AuthTicket {
    credential: Credential,
    generation: u64,
    request_id: Id,
}

struct Shared {
    entries: RwLock<Vec<Entry>>,
    poisoned: AtomicBool,
}

struct Entry {
    key: Arc<()>,
    principal: Id,
    role: Role,
    generation: u64,
}

impl Shared {
    fn check(&self) -> Result<(), AuthError> {
        if self.poisoned.load(Ordering::Acquire) {
            Err(AuthError::Unavailable)
        } else {
            Ok(())
        }
    }

    fn write(&self) -> Result<RwLockWriteGuard<'_, Vec<Entry>>, AuthError> {
        self.check()?;
        let guard = self.entries.write().map_err(|_| AuthError::Unavailable)?;
        self.check()?;
        Ok(guard)
    }

    fn read(&self) -> Result<RwLockReadGuard<'_, Vec<Entry>>, AuthError> {
        self.check()?;
        let guard = self.entries.read().map_err(|_| AuthError::Unavailable)?;
        self.check()?;
        Ok(guard)
    }

    fn try_read(&self) -> Result<RwLockReadGuard<'_, Vec<Entry>>, AuthError> {
        self.check()?;
        // Admission shares a read lock with dispatch. Never wait on an async
        // executor if a trusted mutation currently owns/waits for the writer.
        let guard = self
            .entries
            .try_read()
            .map_err(|_| AuthError::Unavailable)?;
        self.check()?;
        Ok(guard)
    }
}

// std RwLock only poisons after a WRITER panic. Dispatch holds a reader, so
// explicitly retain fail-closed poisoning on callback unwind as well.
struct DispatchPoison<'a>(&'a Shared);
impl Drop for DispatchPoison<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.poisoned.store(true, Ordering::Release);
        }
    }
}

impl Default for CredentialAuthority {
    fn default() -> Self {
        Self::new()
    }
}

impl CredentialAuthority {
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            entries: RwLock::new(Vec::new()),
            poisoned: AtomicBool::new(false),
        }))
    }

    pub fn authenticator(&self) -> Authenticator {
        Authenticator(Arc::clone(&self.0))
    }

    pub fn issue(&self, principal: Id, role: Role) -> Result<Credential, AuthError> {
        let key = Arc::new(());
        self.0.write()?.push(Entry {
            key: Arc::clone(&key),
            principal,
            role,
            generation: 1,
        });
        Ok(Credential {
            authority: Arc::clone(&self.0),
            key,
        })
    }

    pub fn revoke(&self, credential: &Credential) -> Result<(), AuthError> {
        check_authority(&self.0, credential)?;
        let mut entries = self.0.write()?;
        let index = find(&entries, credential)?;
        entries.remove(index);
        Ok(())
    }

    /// Invalidates old tickets even when setting the same role. The credential
    /// handle can obtain fresh tickets; revoked handles can never be reactivated.
    pub fn change_role(&self, credential: &Credential, role: Role) -> Result<(), AuthError> {
        check_authority(&self.0, credential)?;
        let mut entries = self.0.write()?;
        let index = find(&entries, credential)?;
        let Some(generation) = entries[index].generation.checked_add(1) else {
            entries.remove(index); // exhaustion must not leave old tickets valid
            return Err(AuthError::Unavailable);
        };
        entries[index].generation = generation;
        entries[index].role = role;
        Ok(())
    }
}

impl Authenticator {
    /// Validate a local binding without creating a request or assigning an owner.
    pub fn validate(&self, credential: &Credential) -> Result<(), AuthError> {
        check_authority(&self.0, credential)?;
        find(&self.0.try_read()?, credential)?;
        Ok(())
    }

    /// Nonblocking admission concurrent with dispatch. A contended writer or
    /// poisoned authority is unavailable, never waited for on the caller thread.
    pub fn ticket(&self, credential: &Credential, request_id: Id) -> Result<AuthTicket, AuthError> {
        check_authority(&self.0, credential)?;
        let entries = self.0.try_read()?;
        let entry = &entries[find(&entries, credential)?];
        Ok(AuthTicket {
            credential: credential.clone(),
            generation: entry.generation,
            request_id,
        })
    }

    /// Call in the worker at actual dispatch, not at mailbox admission. Holds the
    /// authority lock through a bounded synchronous callback, so revoke/change
    /// cannot complete between validation and dispatch. No await, reentry into
    /// this authority, or deferred work in the callback. A revocation does not
    /// stop an operation that already dispatched. A panic poisons the authority.
    /// The borrowed context cannot be moved out and queued for later use.
    pub fn dispatch<T>(
        &self,
        ticket: &AuthTicket,
        operation: impl FnOnce(&AccessContext) -> T,
    ) -> Result<T, AuthError> {
        check_authority(&self.0, &ticket.credential)?;
        let entries = self.0.read()?;
        let entry = &entries[find(&entries, &ticket.credential)?];
        if entry.generation != ticket.generation {
            return Err(AuthError::Unauthorized);
        }
        let context = AccessContext::new(
            entry.principal.clone(),
            entry.role,
            ticket.request_id.clone(),
        );
        let poison = DispatchPoison(&self.0);
        let result = operation(&context);
        drop(poison);
        drop(entries);
        Ok(result)
    }
}

fn check_authority(shared: &Arc<Shared>, credential: &Credential) -> Result<(), AuthError> {
    if Arc::ptr_eq(shared, &credential.authority) {
        Ok(())
    } else {
        Err(AuthError::Unauthorized)
    }
}

fn find(entries: &[Entry], credential: &Credential) -> Result<usize, AuthError> {
    entries
        .iter()
        .position(|entry| Arc::ptr_eq(&entry.key, &credential.key))
        .ok_or(AuthError::Unauthorized)
}

macro_rules! redacted_debug {
    ($($name:ident),+ $(,)?) => {$ (
        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($name), "([REDACTED])"))
            }
        }
    )+};
}
redacted_debug!(CredentialAuthority, Authenticator, Credential, AuthTicket);

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> Id {
        Id::try_from("private-principal".to_owned()).unwrap()
    }

    #[test]
    fn dispatch_serializes_validation_and_callback_against_mutations() {
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id(), Role::Tester).unwrap();
        let client = authority.authenticator();
        let ticket = client.ticket(&credential, id()).unwrap();
        client
            .dispatch(&ticket, |_| {
                assert!(matches!(
                    authority.0.entries.try_write(),
                    Err(std::sync::TryLockError::WouldBlock)
                ));
                client.validate(&credential).unwrap();
                client.ticket(&credential, id()).unwrap();
            })
            .unwrap();
        authority.revoke(&credential).unwrap();
        assert_eq!(
            client.dispatch(&ticket, |_| panic!("revoked dispatch")),
            Err(AuthError::Unauthorized)
        );
    }

    #[test]
    fn admission_shares_dispatch_read_lock_but_never_waits_for_a_writer() {
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id(), Role::Tester).unwrap();
        let client = authority.authenticator();
        let ticket = client.ticket(&credential, id()).unwrap();
        client
            .dispatch(&ticket, |_| {
                client.ticket(&credential, id()).unwrap();
                client.validate(&credential).unwrap();
            })
            .unwrap();
        let writer = authority.0.write().unwrap();
        assert_eq!(
            client.ticket(&credential, id()).unwrap_err(),
            AuthError::Unavailable
        );
        assert_eq!(client.validate(&credential), Err(AuthError::Unavailable));
        drop(writer);
        client.ticket(&credential, id()).unwrap();
    }

    #[test]
    fn unknown_local_handle_is_rejected() {
        let authority = CredentialAuthority::new();
        let unknown = Credential {
            authority: Arc::clone(&authority.0),
            key: Arc::new(()),
        };
        let client = authority.authenticator();
        assert_eq!(
            client.ticket(&unknown, id()).unwrap_err(),
            AuthError::Unauthorized
        );
        assert_eq!(authority.revoke(&unknown), Err(AuthError::Unauthorized));
        assert_eq!(
            authority.change_role(&unknown, Role::Tester),
            Err(AuthError::Unauthorized)
        );
        let ticket = AuthTicket {
            credential: unknown,
            generation: 1,
            request_id: id(),
        };
        assert_eq!(
            client.dispatch(&ticket, |_| panic!("must not dispatch")),
            Err(AuthError::Unauthorized)
        );
    }

    #[test]
    fn generation_exhaustion_revokes_instead_of_wrapping() {
        let authority = CredentialAuthority::new();
        let credential = authority.issue(id(), Role::Tester).unwrap();
        authority.0.write().unwrap()[0].generation = u64::MAX;
        let client = authority.authenticator();
        let ticket = client.ticket(&credential, id()).unwrap();
        assert_eq!(
            authority.change_role(&credential, Role::Observer),
            Err(AuthError::Unavailable)
        );
        assert_eq!(
            client.dispatch(&ticket, |_| ()),
            Err(AuthError::Unauthorized)
        );
    }
}
