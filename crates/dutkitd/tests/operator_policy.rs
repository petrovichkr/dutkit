use std::{fs, os::unix::fs::PermissionsExt};

use dutkitd::operator_policy::{OperatorPolicy, OperatorPolicyError};
use tempfile::TempDir;

fn config(dir: &TempDir, value: &str) -> std::path::PathBuf {
    let path = dir.path().join("operators.json");
    fs::write(&path, value).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    path
}

#[test]
fn explicit_uids_only_and_every_reload_invalidates_grants() {
    let dir = TempDir::new().unwrap();
    let policy = OperatorPolicy::new();
    let verifier = policy.verifier();
    assert!(verifier.authorize(0).is_err());
    let path = config(&dir, r#"{"schema_version":1,"operator_uids":[12345]}"#);
    policy.reload(&path).unwrap();
    assert!(verifier.authorize(0).is_err());
    let grant = verifier.authorize(12345).unwrap();
    assert_eq!(verifier.with_authorized(&grant, || 42).unwrap(), 42);
    policy.reload(&path).unwrap();
    assert!(
        verifier
            .with_authorized(&grant, || panic!("stale"))
            .is_err()
    );
    let grant = verifier.authorize(12345).unwrap();
    config(&dir, r#"{"schema_version":1,"operator_uids":[]}"#);
    policy.reload(&path).unwrap();
    config(&dir, r#"{"schema_version":1,"operator_uids":[12345,0]}"#);
    policy.reload(&path).unwrap();
    assert!(
        verifier
            .with_authorized(&grant, || panic!("readded"))
            .is_err()
    );
    assert!(verifier.authorize(0).is_ok());
}

#[test]
fn invalid_or_unreadable_reload_disables_existing_grants_and_recovers() {
    let dir = TempDir::new().unwrap();
    let policy = OperatorPolicy::new();
    let verifier = policy.verifier();
    let valid = r#"{"schema_version":1,"operator_uids":[12345]}"#;
    let path = config(&dir, valid);
    for bad in [
        r#"{"schema_version":2,"operator_uids":[12345]}"#,
        r#"{"schema_version":1,"operator_uids":[12345,12345]}"#,
        r#"{"schema_version":1,"operator_uids":[-1]}"#,
        r#"{"schema_version":1,"operator_uids":[4294967296]}"#,
        r#"{"schema_version":1,"operator_uids":[],"extra":true}"#,
        r#"{"schema_version":1,"schema_version":1,"operator_uids":[]}"#,
        r#"{"schema_version":1}"#,
        "not json",
    ] {
        config(&dir, valid);
        policy.reload(&path).unwrap();
        let grant = verifier.authorize(12345).unwrap();
        config(&dir, bad);
        assert!(policy.reload(&path).is_err());
        assert!(verifier.authorize(12345).is_err());
        assert!(
            verifier
                .with_authorized(&grant, || panic!("invalid"))
                .is_err()
        );
    }
    config(&dir, valid);
    policy.reload(&path).unwrap();
    let grant = verifier.authorize(12345).unwrap();
    fs::remove_file(&path).unwrap();
    assert!(policy.reload(&path).is_err());
    assert!(verifier.with_authorized(&grant, || ()).is_err());
    config(&dir, valid);
    policy.reload(&path).unwrap();
    assert!(verifier.authorize(12345).is_ok());
}

#[test]
fn grants_are_bound_to_the_issuing_authority_and_debug_is_redacted() {
    let dir = TempDir::new().unwrap();
    let path = config(&dir, r#"{"schema_version":1,"operator_uids":[12345]}"#);
    let first = OperatorPolicy::new();
    let second = OperatorPolicy::new();
    first.reload(&path).unwrap();
    second.reload(&path).unwrap();
    let grant = first.verifier().authorize(12345).unwrap();
    assert_eq!(
        second.verifier().with_authorized(&grant, || ()),
        Err(OperatorPolicyError::Denied)
    );
    assert!(!format!("{first:?} {grant:?} {:?}", first.verifier()).contains("12345"));
}

#[test]
fn oversized_policy_is_rejected() {
    let dir = TempDir::new().unwrap();
    let policy = OperatorPolicy::new();
    let path = config(&dir, &" ".repeat(65_537));
    assert!(policy.reload(&path).is_err());
    let uids: Vec<u32> = (0..4097).collect();
    config(
        &dir,
        &serde_json::json!({"schema_version":1,"operator_uids":uids}).to_string(),
    );
    assert!(policy.reload(&path).is_err());
}
