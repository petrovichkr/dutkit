#![cfg(target_os = "linux")]

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

use dutkitd::runtime_dir::RuntimeDir;
use tempfile::TempDir;

#[test]
fn descriptor_anchors_database_path_without_opening_database() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("private");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(path.join("foreign"), b"preserve").unwrap();
    let guard = RuntimeDir::open_existing(&path).unwrap();
    assert!(!guard.database_path().exists());
    let moved = root.path().join("moved");
    fs::rename(&path, &moved).unwrap();
    fs::create_dir(&path).unwrap();
    fs::write(guard.database_path(), b"anchored").unwrap();
    assert_eq!(fs::read(moved.join("runtime.sqlite")).unwrap(), b"anchored");
    assert!(!path.join("runtime.sqlite").exists());
    assert_eq!(fs::read(moved.join("foreign")).unwrap(), b"preserve");
}

#[test]
fn refuses_missing_files_modes_and_symlinks_without_repairing_them() {
    let root = TempDir::new().unwrap();
    assert!(RuntimeDir::open_existing(&root.path().join("missing")).is_err());
    let path = root.path().join("private");
    fs::create_dir(&path).unwrap();
    for mode in [0o755, 0o770, 0o777, 0o1700, 0o500] {
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        assert!(RuntimeDir::open_existing(&path).is_err());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o7777,
            mode
        );
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let link = root.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(RuntimeDir::open_existing(&link).is_err());
    assert!(RuntimeDir::open_existing(&link.join("child")).is_err());
    assert!(RuntimeDir::open_existing(&link.join("..")).is_err());
    let child = path.join("child");
    fs::create_dir(&child).unwrap();
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(RuntimeDir::open_existing(&path.join("./child")).is_err());
    assert!(RuntimeDir::open_existing(std::path::Path::new("relative")).is_err());
    let file = root.path().join("file");
    fs::write(&file, b"foreign").unwrap();
    assert!(RuntimeDir::open_existing(&file).is_err());
    assert_eq!(fs::read(file).unwrap(), b"foreign");
}
