#![cfg(target_os = "linux")]

use dutkit_core::lifecycle::{
    DesiredFile, LifecycleError, LocalApproval, ManagedPlan, apply_plan, inspect, parse_bundle,
    plan_recovery, plan_rollback, plan_setup, plan_uninstall, plan_upgrade,
};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

fn private_dir(path: &Path) {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}
fn fixture() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    private_dir(&root.path().join("systemd"));
    private_dir(&root.path().join("sshd"));
    root
}
fn files(value: &[u8]) -> Vec<DesiredFile> {
    vec![
        DesiredFile::new("systemd/foo.service", value.to_vec()),
        DesiredFile::new("sshd/foo.conf", b"config".to_vec()),
    ]
}
fn apply(plan: &ManagedPlan) {
    apply_plan(plan, Some(LocalApproval::for_plan(plan))).unwrap();
}

#[test]
fn nested_setup_upgrade_backup_rollback_uninstall_preserve_all_foreign_directories() {
    let root = fixture();
    private_dir(&root.path().join("empty"));
    fs::write(root.path().join("systemd/foreign"), b"keep").unwrap();
    let plan = plan_setup(root.path(), files(b"one"), "v1").unwrap();
    assert!(
        plan.review()
            .iter()
            .any(|r| r.path == "systemd/foo.service")
    );
    assert_eq!(apply_plan(&plan, None), Err(LifecycleError::Declined));
    apply(&plan);
    assert!(
        plan_setup(root.path(), files(b"one"), "v1")
            .unwrap()
            .is_noop()
    );
    apply(&plan_upgrade(root.path(), files(b"two"), "v2").unwrap());
    let backup: serde_json::Value =
        serde_json::from_slice(&fs::read(root.path().join(".dutkit-backup.json")).unwrap())
            .unwrap();
    assert_eq!(backup["schema"], 1);
    assert_eq!(
        backup["files"]["systemd/foo.service"],
        serde_json::json!([111, 110, 101])
    );
    apply(&plan_rollback(root.path()).unwrap());
    assert_eq!(
        fs::read(root.path().join("systemd/foo.service")).unwrap(),
        b"one"
    );
    assert_eq!(
        inspect(root.path()).unwrap().owned,
        ["sshd/foo.conf", "systemd/foo.service"]
    );
    apply(&plan_uninstall(root.path()).unwrap());
    assert_eq!(
        fs::read(root.path().join("systemd/foreign")).unwrap(),
        b"keep"
    );
    for folder in ["systemd", "sshd", "empty"] {
        assert!(root.path().join(folder).is_dir());
    }
    assert!(!root.path().join("sshd/foo.conf").exists());
}

#[test]
fn nested_bundle_and_strict_paths() {
    let (version, desired) = parse_bundle(
        br#"schema_version = 1
version = "v1"
[[files]]
path = "systemd/foo.service"
content = "text"
"#,
    )
    .unwrap();
    let root = fixture();
    apply(&plan_setup(root.path(), desired, &version).unwrap());
    for name in [
        "/systemd/x",
        "systemd//x",
        "systemd/./x",
        "systemd/../x",
        "systemd/",
        "systemd/.hidden",
        ".hidden/x",
        "systemd/.dutkit-manifest.json",
        "a/b/c/d/e/f",
    ] {
        assert!(
            matches!(
                plan_upgrade(root.path(), vec![DesiredFile::new(name, vec![])], "v2"),
                Err(LifecycleError::InvalidInput)
            ),
            "{name}"
        );
    }
}

#[test]
fn absent_parents_and_directory_leaves_never_write_or_create() {
    let root = fixture();
    for name in ["missing/file", "systemd/missing/file", "systemd"] {
        assert!(plan_setup(root.path(), vec![DesiredFile::new(name, vec![])], "v1").is_err());
    }
    assert!(!root.path().join("missing").exists());
    assert!(!root.path().join(".dutkit-pending.json").exists());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
}

#[test]
fn empty_directory_changes_and_parent_replacements_invalidate_review_before_writes() {
    let root = fixture();
    let plan = plan_setup(root.path(), files(b"one"), "v1").unwrap();
    private_dir(&root.path().join("empty"));
    assert_eq!(
        apply_plan(&plan, Some(LocalApproval::for_plan(&plan))),
        Err(LifecycleError::StalePlan)
    );
    let plan = plan_setup(root.path(), files(b"one"), "v1").unwrap();
    fs::rename(root.path().join("systemd"), root.path().join("old")).unwrap();
    private_dir(&root.path().join("systemd"));
    assert_eq!(
        apply_plan(&plan, Some(LocalApproval::for_plan(&plan))),
        Err(LifecycleError::StalePlan)
    );
    assert!(!root.path().join(".dutkit-pending.json").exists());
    assert_eq!(fs::read_dir(root.path().join("old")).unwrap().count(), 0);
}

#[test]
fn nested_aliases_special_nodes_modes_and_managed_overlap_fail_closed() {
    use std::os::unix::fs::symlink;
    let root = fixture();
    let external = tempfile::tempdir().unwrap();
    symlink(external.path(), root.path().join("alias")).unwrap();
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
    fs::remove_file(root.path().join("alias")).unwrap();
    symlink("/etc/passwd", root.path().join("sshd/alias")).unwrap();
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
    fs::remove_file(root.path().join("sshd/alias")).unwrap();
    fs::write(root.path().join("sshd/source"), b"foreign").unwrap();
    fs::hard_link(
        root.path().join("sshd/source"),
        root.path().join("sshd/link"),
    )
    .unwrap();
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
    fs::remove_file(root.path().join("sshd/link")).unwrap();
    fs::set_permissions(root.path().join("sshd"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
    fs::set_permissions(root.path().join("sshd"), fs::Permissions::from_mode(0o700)).unwrap();
    for marker in [
        ".dutkit-manifest.json",
        ".dutkit-backup.json",
        ".dutkit-pending.json",
        ".dutkit-write.tmp",
    ] {
        fs::write(root.path().join("sshd").join(marker), b"foreign").unwrap();
        assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
        assert_eq!(
            fs::read(root.path().join("sshd").join(marker)).unwrap(),
            b"foreign"
        );
        fs::remove_file(root.path().join("sshd").join(marker)).unwrap();
    }
    assert_eq!(fs::read_dir(external.path()).unwrap().count(), 0);
}

#[test]
fn nested_recovery_under_schema_one_and_unknown_bytes_preserved() {
    let root = fixture();
    let path = root.path().join("systemd/foo.service");
    fs::write(&path, b"after").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let marker = root.path().join(".dutkit-pending.json");
    fs::write(&marker, br#"{"schema":1,"changes":[{"path":"systemd/foo.service","before":null,"after":[97,102,116,101,114]}]}"#).unwrap();
    fs::set_permissions(&marker, fs::Permissions::from_mode(0o600)).unwrap();
    let plan = plan_recovery(root.path()).unwrap();
    assert!(
        plan.review()
            .iter()
            .any(|r| r.path == "systemd/foo.service")
    );
    fs::write(&path, b"foreign").unwrap();
    assert!(plan_recovery(root.path()).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"foreign");
    fs::write(&path, b"after").unwrap();
    apply(&plan_recovery(root.path()).unwrap());
    assert!(!path.exists());
    assert!(root.path().join("systemd").is_dir());
    assert!(!marker.exists());
}

#[test]
fn bounded_directory_count_depth_and_entries() {
    let root = fixture();
    let mut parent = root.path().to_owned();
    for _ in 0..4 {
        parent = parent.join("deep");
        private_dir(&parent);
    }
    apply(
        &plan_setup(
            root.path(),
            vec![DesiredFile::new("deep/deep/deep/deep/file", vec![])],
            "v1",
        )
        .unwrap(),
    );
    private_dir(&parent.join("too-deep"));
    assert!(plan_uninstall(root.path()).is_err());
    let root = fixture();
    for n in 0..15 {
        private_dir(&root.path().join(format!("folder{n}")));
    }
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
    let root = fixture();
    for n in 0..128 {
        fs::write(root.path().join("sshd").join(format!("file{n}")), b"").unwrap();
    }
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
}

#[test]
fn managed_roots_cannot_overlap_in_either_direction() {
    let root = fixture();
    // Managing the parent must not make its existing private child available
    // as a separate independent managed root.
    apply(&plan_setup(root.path(), files(b"one"), "v1").unwrap());
    assert!(plan_setup(
        &root.path().join("systemd"),
        vec![DesiredFile::new("second", b"two".to_vec())],
        "v1"
    ).is_err());
    assert!(!root.path().join("systemd/second").exists());
}

#[test]
fn snapshot_byte_budget_reserves_journal_and_temporary_files_before_writes() {
    let root = fixture();
    for n in 0..8 {
        fs::write(root.path().join("systemd").join(format!("large{n}")), vec![b'x'; 1_048_576]).unwrap();
    }
    assert!(plan_setup(root.path(), files(b"one"), "v1").is_err());
    assert!(!root.path().join(".dutkit-pending.json").exists());
}
