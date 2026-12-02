use dutkit_core::{
    clock::Clock,
    config::Config,
    gateway::GatewayCore,
    policy::Role,
    resources::{DeviceCatalog, DeviceIdentity, ObservationState},
    storage::JournalError,
};
use dutkit_protocol::{AcquireRequest, ErrorCode, Id, TtlSeconds};
use dutkitd::auth::{AuthError, CredentialAuthority};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    time::Duration,
};

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}

#[test]
fn revocation_rejects_queued_and_future_tickets_without_dispatch() {
    let authority = CredentialAuthority::new();
    let client = authority.authenticator();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let ticket = client.ticket(&credential, id("request")).unwrap();
    authority.revoke(&credential).unwrap();
    assert_eq!(
        client.dispatch(&ticket, |_| panic!("revoked dispatch")),
        Err(AuthError::Unauthorized)
    );
    assert_eq!(
        client.ticket(&credential, id("next")).unwrap_err(),
        AuthError::Unauthorized
    );
    assert_eq!(
        authority.change_role(&credential, Role::Tester),
        Err(AuthError::Unauthorized)
    );
    let replacement = authority.issue(id("alice"), Role::Tester).unwrap();
    assert!(
        client
            .dispatch(&client.ticket(&replacement, id("new")).unwrap(), |_| ())
            .is_ok()
    );
    assert_eq!(
        client.dispatch(&ticket, |_| ()),
        Err(AuthError::Unauthorized)
    );
}

#[test]
fn role_changes_reject_old_generation_including_same_role_and_role_restoration() {
    let authority = CredentialAuthority::new();
    let client = authority.authenticator();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let old = client.ticket(&credential, id("old")).unwrap();
    for role in [Role::Tester, Role::Observer, Role::Tester] {
        authority.change_role(&credential, role).unwrap();
        assert_eq!(
            client.dispatch(&old, |_| panic!("stale dispatch")),
            Err(AuthError::Unauthorized)
        );
        let fresh = client.ticket(&credential, id("fresh")).unwrap();
        assert_eq!(client.dispatch(&fresh, |_| 42), Ok(42));
    }
}

#[test]
fn cross_authority_credentials_and_tickets_cannot_be_used_or_mutated() {
    let first = CredentialAuthority::new();
    let second = CredentialAuthority::new();
    let credential = first.issue(id("alice"), Role::Tester).unwrap();
    let client = first.authenticator();
    let ticket = client.ticket(&credential, id("request")).unwrap();
    // Populate both authorities to catch accidental slot/index identity.
    second.issue(id("alice"), Role::Tester).unwrap();
    assert_eq!(
        second
            .authenticator()
            .ticket(&credential, id("request"))
            .unwrap_err(),
        AuthError::Unauthorized
    );
    assert_eq!(
        second
            .authenticator()
            .dispatch(&ticket, |_| panic!("foreign dispatch")),
        Err(AuthError::Unauthorized)
    );
    assert_eq!(second.revoke(&credential), Err(AuthError::Unauthorized));
    assert_eq!(
        second.change_role(&credential, Role::Observer),
        Err(AuthError::Unauthorized)
    );
    assert_eq!(client.dispatch(&ticket, |_| ()), Ok(()));
}

#[test]
fn synchronization_poison_fails_closed_for_every_surface() {
    let authority = CredentialAuthority::new();
    let client = authority.authenticator();
    let credential = authority.issue(id("alice"), Role::Tester).unwrap();
    let ticket = client.ticket(&credential, id("request")).unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(
            || client.dispatch(&ticket, |_| panic!("fault"))
        ))
        .is_err()
    );
    assert_eq!(
        client.dispatch(&ticket, |_| panic!("poison dispatch")),
        Err(AuthError::Unavailable)
    );
    assert_eq!(
        client.ticket(&credential, id("request")).unwrap_err(),
        AuthError::Unavailable
    );
    assert_eq!(
        authority.issue(id("bob"), Role::Tester).unwrap_err(),
        AuthError::Unavailable
    );
    assert_eq!(authority.revoke(&credential), Err(AuthError::Unavailable));
    assert_eq!(
        authority.change_role(&credential, Role::Observer),
        Err(AuthError::Unavailable)
    );
}

#[test]
fn debug_does_not_expose_principals_requests_roles_or_handle_identity() {
    let authority = CredentialAuthority::new();
    let client = authority.authenticator();
    let credential = authority
        .issue(id("sensitive-owner"), Role::Tester)
        .unwrap();
    let ticket = client.ticket(&credential, id("sensitive-request")).unwrap();
    assert_eq!(format!("{authority:?}"), "CredentialAuthority([REDACTED])");
    assert_eq!(format!("{client:?}"), "Authenticator([REDACTED])");
    assert_eq!(format!("{credential:?}"), "Credential([REDACTED])");
    assert_eq!(format!("{ticket:?}"), "AuthTicket([REDACTED])");
}

struct FixedClock;
impl Clock for FixedClock {
    fn elapsed(&self) -> Duration {
        Duration::ZERO
    }
}

#[test]
fn core_ownership_and_role_come_from_authority_not_request_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let catalog = DeviceCatalog::from_config(
        &Config::parse(include_str!("../../../config/lab.example.toml")).unwrap(),
    );
    let mut core =
        GatewayCore::open(&dir.path().join("runtime.sqlite"), catalog, FixedClock).unwrap();
    for (device, identity) in [
        ("bench-uart-01", "mock-uart"),
        ("bench-probe-01", "mock-probe"),
    ] {
        core.observe(
            device,
            ObservationState::Ready {
                identity: DeviceIdentity::try_from(identity.to_owned()).unwrap(),
            },
        )
        .unwrap();
    }
    let authority = CredentialAuthority::new();
    let client = authority.authenticator();
    let alice = authority.issue(id("alice"), Role::Tester).unwrap();
    let bob = authority.issue(id("bob"), Role::Tester).unwrap();
    // Request IDs are caller metadata, not owner assertions.
    let ticket = client.ticket(&alice, id("bob")).unwrap();
    let request = AcquireRequest {
        device_id: id("bench-uart-01"),
        ttl_seconds: TtlSeconds::try_from(15).unwrap(),
    };
    let lease = client
        .dispatch(&ticket, |ctx| core.acquire(ctx, &request))
        .unwrap()
        .unwrap();
    let foreign = client.ticket(&bob, id("alice")).unwrap();
    assert_eq!(
        client
            .dispatch(&foreign, |ctx| core.release(ctx, &lease.lease_id))
            .unwrap(),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
    authority.change_role(&alice, Role::Observer).unwrap();
    assert_eq!(
        client.dispatch(&ticket, |_| ()),
        Err(AuthError::Unauthorized)
    );
    let fresh = client.ticket(&alice, id("bob")).unwrap();
    // Downgraded owner retains safe release, but cannot acquire again.
    client
        .dispatch(&fresh, |ctx| core.release(ctx, &lease.lease_id))
        .unwrap()
        .unwrap();
    assert_eq!(
        client
            .dispatch(&fresh, |ctx| core.acquire(ctx, &request))
            .unwrap(),
        Err(JournalError::Domain(ErrorCode::Forbidden))
    );
}
