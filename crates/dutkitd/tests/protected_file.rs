#![cfg(target_os = "linux")]
use dutkitd::protected_file::read_private_file;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};

fn private(path: &std::path::Path, data: &[u8]) {
    fs::write(path, data).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn bounded_private_regular_file_is_read_without_modification_or_secret_diagnostics() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("secret-path");
    private(&file, b"private-token-fixture");
    assert_eq!(
        read_private_file(&file, 128).unwrap(),
        b"private-token-fixture"
    );
    assert!(read_private_file(&file, 4).is_err());
    let error = read_private_file(&dir.path().join("missing-secret-path"), 128).unwrap_err();
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(!text.contains("private-token-fixture"));
        assert!(!text.contains("secret-path"));
    }
    assert_eq!(fs::read(&file).unwrap(), b"private-token-fixture");
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(read_private_file(&file, 0).is_err());
    assert!(read_private_file(&file, 1_048_577).is_err());
}

#[test]
fn unsafe_modes_symlinks_hardlinks_and_nonregular_inputs_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("policy");
    private(&file, b"{}");
    for mode in [0o400, 0o640, 0o644, 0o660, 0o1600] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        assert!(read_private_file(&file, 128).is_err(), "mode {mode:o}");
    }
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.path().join("link");
    symlink(&file, &link).unwrap();
    assert!(read_private_file(&link, 128).is_err());
    let hard = dir.path().join("hard");
    fs::hard_link(&file, &hard).unwrap();
    assert!(read_private_file(&file, 128).is_err());
    assert!(read_private_file(dir.path(), 128).is_err());
    let fifo = dir.path().join("fifo");
    rustix::fs::mkfifoat(
        rustix::fs::CWD,
        &fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
    )
    .unwrap();
    assert!(read_private_file(&fifo, 128).is_err());
}

#[test]
fn ancestor_symlinks_and_untrusted_writable_directories_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child");
    fs::create_dir(&child).unwrap();
    let file = child.join("policy");
    private(&file, b"{}");
    let alias = dir.path().join("alias");
    symlink(&child, &alias).unwrap();
    assert!(read_private_file(&alias.join("policy"), 128).is_err());
    assert!(read_private_file(&child.join("../child/policy"), 128).is_err());
    fs::set_permissions(&child, fs::Permissions::from_mode(0o777)).unwrap();
    assert!(read_private_file(&file, 128).is_err());
}
