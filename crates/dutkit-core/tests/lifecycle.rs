#![cfg(target_os = "linux")]

use dutkit_core::lifecycle::{
    DesiredFile, LocalApproval, apply_plan, inspect, plan_rollback, plan_setup, plan_uninstall,
    plan_upgrade,
};
use std::{fs, os::unix::fs::PermissionsExt};

fn desired(bytes: &[u8]) -> Vec<DesiredFile> {
    vec![DesiredFile::new("config.toml", bytes.to_vec())]
}

#[test]
fn setup_upgrade_rollback_uninstall_preserve_foreign() {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(root.path().join("foreign"), b"keep").unwrap();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&plan, None).unwrap_err();
    assert!(!root.path().join("config.toml").exists());
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    let repeat = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    assert!(repeat.is_noop());
    let upgrade = plan_upgrade(root.path(), desired(b"two"), "v2").unwrap();
    apply_plan(&upgrade, Some(LocalApproval::for_plan(&upgrade))).unwrap();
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
    let root = tempfile::tempdir().unwrap();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    fs::write(root.path().join("foreign"), b"new").unwrap();
    assert!(apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).is_err());
    assert!(!root.path().join("config.toml").exists());
    fs::write(root.path().join("config.toml"), b"one").unwrap();
    assert!(plan_setup(root.path(), desired(b"one"), "v1").is_err());
}

#[test]
fn edited_owned_or_corrupt_manifest_never_mutates() {
    let root = tempfile::tempdir().unwrap();
    let plan = plan_setup(root.path(), desired(b"one"), "v1").unwrap();
    apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
    fs::write(root.path().join("config.toml"), b"manual").unwrap();
    assert!(plan_uninstall(root.path()).is_err());
    assert!(plan_upgrade(root.path(), desired(b"two"), "v2").is_err());
    fs::write(root.path().join(".dutkit-manifest.json"), b"bad").unwrap();
    assert!(plan_setup(root.path(), desired(b"one"), "v1").is_err());
    assert_eq!(fs::read(root.path().join("config.toml")).unwrap(), b"manual");
}

#[test]
fn paths_links_modes_and_approval_are_fail_closed() {
    let root = tempfile::tempdir().unwrap();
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
