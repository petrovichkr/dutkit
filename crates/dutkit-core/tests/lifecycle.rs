#![cfg(target_os = "linux")]

use dutkit_core::lifecycle::{
    DesiredFile, LocalApproval, apply_plan, inspect, plan_rollback, plan_setup, plan_uninstall,
    plan_upgrade,
};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
};

fn desired(bytes: &[u8]) -> Vec<DesiredFile> {
    vec![DesiredFile::new("config.toml", bytes.to_vec())]
}

fn private_root() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    root
}

#[test]
fn setup_upgrade_rollback_uninstall_preserve_foreign() {
    let root = private_root();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.path().join("foreign"), b"keep").unwrap();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&plan, None).unwrap_err();
    assert!(!root.path().join("config.toml").exists());
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(".dutkit-manifest.json")).unwrap())
            .unwrap();
    assert_eq!(
        manifest["files"]["config.toml"],
        "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed"
    );
    let repeat = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    assert!(repeat.is_noop());
    let upgrade = plan_upgrade(root.path(), desired(b"two"), "v2").unwrap();
    apply_plan(&upgrade, Some(LocalApproval::for_plan(&upgrade))).unwrap();
    for path in [
        "config.toml",
        ".dutkit-manifest.json",
        ".dutkit-backup.json",
    ] {
        let metadata = fs::metadata(root.path().join(path)).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o7777, 0o600);
        assert_eq!(metadata.nlink(), 1);
        assert_eq!(metadata.uid(), fs::metadata(root.path()).unwrap().uid());
    }
    let backup: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(".dutkit-backup.json")).unwrap())
            .unwrap();
    assert_eq!(backup["manifest"]["version"], "v1");
    assert_eq!(
        backup["files"]["config.toml"],
        serde_json::json!([111, 110, 101])
    );
    let rollback = plan_rollback(root.path()).unwrap();
    apply_plan(&rollback, Some(LocalApproval::for_plan(&rollback))).unwrap();
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"one");
    assert_eq!(inspect(root.path()).unwrap().version.as_deref(), Some("v1"));
    let remove = plan_uninstall(root.path()).unwrap();
    apply_plan(&remove, Some(LocalApproval::for_plan(&remove))).unwrap();
    assert!(!root.path().join("config.toml").exists());
    assert_eq!(fs::read(root.path().join("foreign")).unwrap(), b"keep");
}

#[test]
fn foreign_identical_and_stale_plans_are_rejected() {
    let root = private_root();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    fs::write(root.path().join("foreign"), b"new").unwrap();
    assert!(apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).is_err());
    assert!(!root.path().join("config.toml").exists());
    fs::write(root.path().join("config.toml"), b"one").unwrap();
    assert!(plan_setup(root.path(), desired(b"one"), "v1").is_err());
}

#[test]
fn edited_owned_or_corrupt_manifest_never_mutates() {
    let root = private_root();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    fs::write(root.path().join("config.toml"), b"manual").unwrap();
    assert_eq!(inspect(root.path()).unwrap().drift, ["config.toml"]);
    assert!(plan_uninstall(root.path()).is_err());
    assert!(plan_upgrade(root.path(), desired(b"two"), "v2").is_err());
    fs::write(root.path().join(".dutkit-manifest.json"), b"bad").unwrap();
    assert!(plan_setup(root.path(), desired(b"one"), "v1").is_err());
    assert_eq!(
        fs::read(root.path().join("config.toml")).unwrap(),
        b"manual"
    );
}

#[test]
fn paths_links_modes_and_approval_are_fail_closed() {
    let root = private_root();
    for path in ["../escape", "/absolute", "a/b", ".dutkit-manifest.json"] {
        assert!(plan_setup(root.path(), vec![DesiredFile::new(path, vec![])], "v1").is_err());
    }
    let first = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    let second = plan_setup(root.path(), desired(b"two"), "v1").unwrap();
    assert!(apply_plan(&second, Some(LocalApproval::for_plan(&first))).is_err());
    std::os::unix::fs::symlink("/etc/passwd", root.path().join("config.toml")).unwrap();
    assert!(plan_setup(root.path(), desired(b"one"), "v1").is_err());
    fs::remove_file(root.path().join("config.toml")).unwrap();
    fs::write(root.path().join("source"), b"x").unwrap();
    fs::hard_link(root.path().join("source"), root.path().join("config.toml")).unwrap();
    assert!(plan_setup(root.path(), desired(b"one"), "v1").is_err());
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(plan_uninstall(root.path()).is_err());
}

#[test]
fn mode_drift_and_same_bytes_replacement_invalidate_plans() {
    let root = private_root();
    let setup = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&setup, Some(LocalApproval::for_plan(&setup))).unwrap();
    let remove = plan_uninstall(root.path()).unwrap();
    fs::remove_file(root.path().join("config.toml")).unwrap();
    fs::write(root.path().join("config.toml"), b"one").unwrap();
    assert!(apply_plan(&remove, Some(LocalApproval::for_plan(&remove))).is_err());
    fs::set_permissions(
        root.path().join("config.toml"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(inspect(root.path()).unwrap().drift, ["config.toml"]);
    assert!(plan_uninstall(root.path()).is_err());
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"one");
}

#[test]
fn no_root_creation_or_symlink_ancestor_traversal() {
    let parent = private_root();
    let absent = parent.path().join("absent");
    assert!(plan_setup(&absent, desired(b"one"), "v1").is_err());
    assert!(!absent.exists());
    let real = private_root();
    let alias = parent.path().join("alias");
    std::os::unix::fs::symlink(real.path(), &alias).unwrap();
    assert!(plan_setup(&alias, desired(b"one"), "v1").is_err());
    assert_eq!(fs::read_dir(real.path()).unwrap().count(), 0);
}

#[test]
fn upgrade_and_rollback_refuse_foreign_collision_or_edited_current() {
    let root = private_root();
    let setup = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&setup, Some(LocalApproval::for_plan(&setup))).unwrap();
    fs::write(root.path().join("other"), b"foreign").unwrap();
    assert!(
        plan_upgrade(
            root.path(),
            vec![DesiredFile::new("other", b"foreign".to_vec())],
            "v2"
        )
        .is_err()
    );
    let upgrade = plan_upgrade(
        root.path(),
        vec![DesiredFile::new("new", b"two".to_vec())],
        "v2",
    )
    .unwrap();
    apply_plan(&upgrade, Some(LocalApproval::for_plan(&upgrade))).unwrap();
    fs::write(root.path().join("config.toml"), b"one").unwrap();
    assert!(plan_rollback(root.path()).is_err());
    fs::remove_file(root.path().join("config.toml")).unwrap();
    fs::write(root.path().join("new"), b"manual").unwrap();
    assert!(plan_rollback(root.path()).is_err());
    assert_eq!(fs::read(root.path().join("other")).unwrap(), b"foreign");
    assert_eq!(fs::read(root.path().join("new")).unwrap(), b"manual");
}

#[test]
fn bounds_and_unknown_manifest_fields_refuse_before_writes() {
    let root = private_root();
    assert!(
        plan_setup(
            root.path(),
            vec![DesiredFile::new("large", vec![0; 1_048_577])],
            "v1"
        )
        .is_err()
    );
    assert!(plan_setup(root.path(), desired(b"one"), "bad\nversion").is_err());
    assert!(
        plan_setup(
            root.path(),
            vec![DesiredFile::new("x", vec![]), DesiredFile::new("x", vec![])],
            "v1"
        )
        .is_err()
    );
    let setup = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&setup, Some(LocalApproval::for_plan(&setup))).unwrap();
    let path = root.path().join(".dutkit-manifest.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["unexpected"] = serde_json::json!(true);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(plan_uninstall(root.path()).is_err());
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"one");
}

#[test]
fn corrupt_backup_is_not_overwritten_or_deleted() {
    let root = private_root();
    let setup = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&setup, Some(LocalApproval::for_plan(&setup))).unwrap();
    let upgrade = plan_upgrade(root.path(), desired(b"two"), "v2").unwrap();
    apply_plan(&upgrade, Some(LocalApproval::for_plan(&upgrade))).unwrap();
    let backup = root.path().join(".dutkit-backup.json");
    fs::write(&backup, b"corrupt").unwrap();
    assert!(plan_uninstall(root.path()).is_err());
    assert!(plan_upgrade(root.path(), desired(b"three"), "v3").is_err());
    assert!(plan_rollback(root.path()).is_err());
    assert_eq!(fs::read(&backup).unwrap(), b"corrupt");
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"two");
}

#[test]
fn replacement_root_is_not_the_reviewed_directory() {
    let parent = private_root();
    let root = parent.path().join("root");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let plan = plan_setup(&root, desired(b"one"), "v1").unwrap();
    fs::rename(&root, parent.path().join("old-root")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).is_err());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
    assert_eq!(
        fs::read_dir(parent.path().join("old-root"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn directory_lock_blocks_normal_apply_without_creating_any_files() {
    use rustix::fs::{FlockOperation, flock};
    let root = private_root();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    let held = fs::File::open(root.path()).unwrap();
    flock(&held, FlockOperation::NonBlockingLockExclusive).unwrap();
    let result = std::thread::scope(|scope| {
        scope
            .spawn(|| apply_plan(&plan, Some(LocalApproval::for_plan(&plan))))
            .join()
            .unwrap()
    });
    assert_eq!(
        result,
        Err(dutkit_core::lifecycle::LifecycleError::NeedsRecovery)
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    drop(held);
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"one");
}

#[test]
fn directory_lock_blocks_recovery_planning_and_apply_until_live_writer_exits() {
    use dutkit_core::lifecycle::{LifecycleError, plan_recovery};
    use rustix::fs::{FlockOperation, flock};
    let root = private_root();
    let marker = root.path().join(".dutkit-pending.json");
    let bytes = br#"{"schema":1,"changes":[]}"#;
    fs::write(&marker, bytes).unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    let recovery = plan_recovery(root.path()).unwrap();
    let held = fs::File::open(root.path()).unwrap();
    flock(&held, FlockOperation::NonBlockingLockExclusive).unwrap();
    let (planning_blocked, application) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let planning_blocked = matches!(
                    plan_recovery(root.path()),
                    Err(LifecycleError::NeedsRecovery)
                );
                let application = apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery)));
                (planning_blocked, application)
            })
            .join()
            .unwrap()
    });
    assert!(planning_blocked);
    assert_eq!(application, Err(LifecycleError::NeedsRecovery));
    assert_eq!(fs::read(&marker).unwrap(), bytes);
    drop(held);
    let recovery = plan_recovery(root.path()).unwrap();
    apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery))).unwrap();
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}
