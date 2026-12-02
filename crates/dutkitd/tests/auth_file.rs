use dutkit_protocol::Id;
use dutkitd::{
    auth::AuthError,
    auth_file::{BearerRole, CredentialFile, FileCredentialProvider},
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    panic::{AssertUnwindSafe, catch_unwind},
};

fn id(value: &str) -> Id {
    Id::try_from(value.to_owned()).unwrap()
}

fn write(path: &std::path::Path, file: &CredentialFile) {
    fs::write(path, file.to_json().unwrap()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn issuance_round_trip_unchanged_reload_and_explicit_revoke() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let secret = file
        .issue(id("alice-key"), id("alice"), BearerRole::Tester)
        .unwrap();
    assert_eq!(secret.expose_secret().len(), 64);
    assert!(
        !String::from_utf8(file.to_json().unwrap())
            .unwrap()
            .contains(secret.expose_secret())
    );
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let resolver = provider.resolver();
    let auth = provider.authenticator();
    let credential = resolver.resolve(secret.expose_secret()).unwrap();
    assert_eq!(auth.principal(&credential).unwrap(), id("alice"));
    let ticket = auth.ticket(&credential, id("request")).unwrap();
    for _ in 0..3 {
        provider.reload().unwrap();
        assert_eq!(auth.dispatch(&ticket, |_| 42), Ok(42));
    }
    assert!(file.revoke(&id("alice-key")).unwrap());
    write(&path, &file);
    provider.reload().unwrap();
    assert_eq!(auth.dispatch(&ticket, |_| ()), Err(AuthError::Unauthorized));
    assert_eq!(
        resolver.resolve(secret.expose_secret()).unwrap_err(),
        AuthError::Unauthorized
    );
}

#[test]
fn role_changes_invalidate_tickets_removal_and_readd_never_revive_handles() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let secret = file
        .issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let auth = provider.authenticator();
    let resolver = provider.resolver();
    let credential = resolver.resolve(secret.expose_secret()).unwrap();
    let ticket = auth.ticket(&credential, id("request")).unwrap();
    file.credentials[0].role = BearerRole::Observer;
    write(&path, &file);
    provider.reload().unwrap();
    assert_eq!(auth.dispatch(&ticket, |_| ()), Err(AuthError::Unauthorized));
    let fresh = auth.ticket(&credential, id("fresh")).unwrap();
    assert_eq!(auth.dispatch(&fresh, |_| ()), Ok(()));
    let saved = file.clone();
    file.revoke(&id("key")).unwrap();
    write(&path, &file);
    provider.reload().unwrap();
    write(&path, &saved);
    provider.reload().unwrap();
    assert_eq!(auth.validate(&credential), Err(AuthError::Unauthorized));
    let replacement = resolver.resolve(secret.expose_secret()).unwrap();
    auth.validate(&replacement).unwrap();
}

#[test]
fn rotation_and_principal_change_revoke_old_clients() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let old = file
        .issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let auth = provider.authenticator();
    let resolver = provider.resolver();
    let credential = resolver.resolve(old.expose_secret()).unwrap();
    file.revoke(&id("key")).unwrap();
    let new = file
        .issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    write(&path, &file);
    provider.reload().unwrap();
    assert_eq!(auth.validate(&credential), Err(AuthError::Unauthorized));
    assert_eq!(
        resolver.resolve(old.expose_secret()).unwrap_err(),
        AuthError::Unauthorized
    );
    let current = resolver.resolve(new.expose_secret()).unwrap();
    file.credentials[0].principal = id("bob");
    write(&path, &file);
    provider.reload().unwrap();
    assert_eq!(auth.validate(&current), Err(AuthError::Unauthorized));
}

#[test]
fn malformed_or_unreadable_reload_fails_closed_and_recovery_uses_fresh_handles() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let secret = file
        .issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let auth = provider.authenticator();
    let resolver = provider.resolver();
    let mut credential = resolver.resolve(secret.expose_secret()).unwrap();
    for malformed in [true, false] {
        let ticket = auth.ticket(&credential, id("held")).unwrap();
        if malformed {
            fs::write(&path, b"{bad schema").unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        assert!(provider.reload().is_err());
        assert_eq!(
            auth.dispatch(&ticket, |_| panic!("suspended dispatch")),
            Err(AuthError::Unavailable)
        );
        assert_eq!(auth.validate(&credential), Err(AuthError::Unavailable));
        assert_eq!(
            resolver.resolve(secret.expose_secret()).unwrap_err(),
            AuthError::Unavailable
        );
        write(&path, &file);
        provider.reload().unwrap();
        assert_eq!(auth.validate(&credential), Err(AuthError::Unauthorized));
        assert_eq!(auth.dispatch(&ticket, |_| ()), Err(AuthError::Unauthorized));
        credential = resolver.resolve(secret.expose_secret()).unwrap();
    }
}

#[test]
fn strict_schema_rejects_unknown_fields_duplicates_and_noncanonical_digests() {
    let mut file = CredentialFile::default();
    file.issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    let valid = serde_json::to_value(&file).unwrap();
    for (field, value) in [
        ("extra", serde_json::json!(true)),
        ("schema_version", serde_json::json!(2)),
    ] {
        let mut bad = valid.clone();
        bad[field] = value;
        assert!(CredentialFile::parse(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    for (field, value) in [
        ("role", serde_json::json!("operator")),
        ("extra", serde_json::json!(true)),
        ("principal", serde_json::json!("")),
        ("sha256", serde_json::json!("weak")),
        ("sha256", serde_json::json!("A".repeat(64))),
    ] {
        let mut bad = valid.clone();
        bad["credentials"][0][field] = value;
        assert!(CredentialFile::parse(&serde_json::to_vec(&bad).unwrap()).is_err());
    }
    let mut duplicate = file.clone();
    duplicate.credentials.push(file.credentials[0].clone());
    assert!(duplicate.validate().is_err());
    duplicate.credentials[1].credential_id = id("different-id");
    assert!(duplicate.validate().is_err());
    duplicate.credentials[1].sha256 = "f".repeat(64);
    duplicate.credentials[1].credential_id = id("key");
    assert!(duplicate.validate().is_err());
    assert!(
        CredentialFile::parse(br#"{"schema_version":1,"schema_version":1,"credentials":[]}"#)
            .is_err()
    );
}

#[test]
fn token_format_and_debug_errors_do_not_disclose_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let secret = file
        .issue(
            id("sensitive-id"),
            id("sensitive-principal"),
            BearerRole::Tester,
        )
        .unwrap();
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let resolver = provider.resolver();
    for bad in [
        "weak".to_owned(),
        "A".repeat(64),
        format!(" {}", secret.expose_secret()),
        "0".repeat(64),
    ] {
        assert_eq!(resolver.resolve(&bad).unwrap_err(), AuthError::Unauthorized);
    }
    for debug in [
        format!("{file:?}"),
        format!("{:?}", file.credentials[0]),
        format!("{secret:?}"),
        format!("{provider:?}"),
        format!("{resolver:?}"),
    ] {
        assert!(!debug.contains(secret.expose_secret()));
        assert!(!debug.contains("sensitive-"));
    }
    let error =
        CredentialFile::parse(format!("{{\"secret\":\"{}\"}}", secret.expose_secret()).as_bytes())
            .unwrap_err();
    assert!(!format!("{error:?} {error}").contains(secret.expose_secret()));
}

#[test]
fn dispatch_fault_is_permanent_even_after_valid_reload() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let secret = file
        .issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let auth = provider.authenticator();
    let credential = provider.resolver().resolve(secret.expose_secret()).unwrap();
    let ticket = auth.ticket(&credential, id("request")).unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(
            || auth.dispatch(&ticket, |_| panic!("fault"))
        ))
        .is_err()
    );
    assert!(provider.reload().is_err());
    assert_eq!(auth.validate(&credential), Err(AuthError::Unavailable));
}

#[test]
fn reload_waits_for_dispatched_operation_and_revokes_before_returning() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.json");
    let mut file = CredentialFile::default();
    let secret = file
        .issue(id("key"), id("alice"), BearerRole::Tester)
        .unwrap();
    write(&path, &file);
    let provider = FileCredentialProvider::load(&path).unwrap();
    let auth = provider.authenticator();
    let credential = provider.resolver().resolve(secret.expose_secret()).unwrap();
    let ticket = auth.ticket(&credential, id("request")).unwrap();
    file.revoke(&id("key")).unwrap();
    write(&path, &file);
    std::thread::scope(|scope| {
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let dispatch_auth = &auth;
        let dispatch_ticket = &ticket;
        let operation = scope.spawn(move || {
            dispatch_auth
                .dispatch(dispatch_ticket, |_| {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                })
                .unwrap();
        });
        entered_rx.recv().unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let provider = &provider;
        let reload = scope.spawn(move || {
            started_tx.send(()).unwrap();
            provider.reload().unwrap();
            done_tx.send(()).unwrap();
        });
        started_rx.recv().unwrap();
        assert!(matches!(
            done_rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        release_tx.send(()).unwrap();
        operation.join().unwrap();
        reload.join().unwrap();
        done_rx.recv().unwrap();
    });
    assert_eq!(auth.validate(&credential), Err(AuthError::Unauthorized));
    assert_eq!(auth.principal(&credential), Err(AuthError::Unauthorized));
    assert_eq!(auth.dispatch(&ticket, |_| ()), Err(AuthError::Unauthorized));
}
