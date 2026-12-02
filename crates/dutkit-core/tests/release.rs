#![cfg(target_os = "linux")]

use dutkit_core::release::plan_release;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
};

// PUBLIC test fixture seed only: not a release trust root or production signer.
const PUBLIC_TEST_SEED: [u8; 32] = [42; 32];
const DOMAIN: &[u8] = b"DutKit release manifest v1\0";

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    key: PathBuf,
    manifest: String,
    binary: Vec<u8>,
}
fn write(path: &Path, bytes: &[u8], mode: u32) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}
fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn signed(manifest: &[u8], domain: &[u8], seed: [u8; 32]) -> Vec<u8> {
    let message = [domain, manifest].concat();
    SigningKey::from_bytes(&seed)
        .sign(&message)
        .to_bytes()
        .to_vec()
}
impl Fixture {
    fn new(arch: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("bundle");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let key = temp.path().join("trusted-key.toml");
        let public = SigningKey::from_bytes(&PUBLIC_TEST_SEED)
            .verifying_key()
            .to_bytes();
        let hex: String = public.iter().map(|b| format!("{b:02x}")).collect();
        write(
            &key,
            format!("schema_version=1\npublic_key_ed25519=\"{hex}\"\n").as_bytes(),
            0o600,
        );
        let mut binary = vec![0u8; 100_000]; // multiple bounded hashing chunks
        binary[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        binary[16..18].copy_from_slice(&2u16.to_le_bytes());
        binary[18..20]
            .copy_from_slice(&(if arch == "x86_64" { 62u16 } else { 183u16 }).to_le_bytes());
        binary[20..24].copy_from_slice(&1u32.to_le_bytes());
        let manifest = format!(
            "schema_version=1\nproduct=\"dutkit\"\nversion=\"0.1.1\"\ntarget_os=\"debian13\"\ntarget_arch=\"{arch}\"\nruntime_schema=3\n{}",
            ["dutkit", "dutkitd"]
                .iter()
                .map(|name| format!(
                    "[[artifacts]]\nname=\"{name}\"\nsize_bytes={}\nsha256=\"{}\"\n",
                    binary.len(),
                    digest(&binary)
                ))
                .collect::<String>()
        );
        write(&root.join("dutkit"), &binary, 0o600);
        write(&root.join("dutkitd"), &binary, 0o700);
        let fixture = Self {
            temp,
            root,
            key,
            manifest,
            binary,
        };
        fixture.resign();
        fixture
    }
    fn resign(&self) {
        write(
            &self.root.join("manifest.toml"),
            self.manifest.as_bytes(),
            0o600,
        );
        write(
            &self.root.join("manifest.ed25519"),
            &signed(self.manifest.as_bytes(), DOMAIN, PUBLIC_TEST_SEED),
            0o600,
        );
    }
    fn denied(&self) {
        assert!(plan_release(&self.root, &self.key, "x86_64").is_err());
    }
}

#[test]
fn verifies_both_architectures_and_returns_only_safe_review() {
    for arch in ["x86_64", "aarch64"] {
        let f = Fixture::new(arch);
        let review = plan_release(&f.root, &f.key, arch).unwrap();
        assert_eq!(review.scope, "signed_release_review");
        assert_eq!(review.operation, "upgrade");
        assert!(review.signature_verified && review.release_authenticity_verified);
        assert!(
            !review.application_available
                && !review.runtime_database_inspected
                && !review.migration_supported
        );
        assert!(
            !review.installed_state_checked
                && !review.active_operations_checked
                && !review.os_compatibility_verified
                && !review.rollback_available
        );
        assert_eq!(review.trust_source, "explicit_local_public_key");
        assert_eq!(review.runtime_schema, 3);
        assert_eq!(review.version, "0.1.1");
        assert_eq!(review.target_arch, arch);
        assert_eq!(review.target_os, "debian13");
        assert_eq!(review.manifest_sha256, digest(f.manifest.as_bytes()));
        assert_eq!(review.artifacts.len(), 2);
        assert_eq!(review.artifacts[0].sha256, digest(&f.binary));
        assert_eq!(review.artifacts[0].size_bytes, f.binary.len() as u64);
        assert_eq!(review.plan_digest.len(), 64);
        assert_eq!(
            review.plan_digest,
            plan_release(&f.root, &f.key, arch).unwrap().plan_digest
        );
        let text = serde_json::to_string(&review).unwrap();
        assert!(!text.contains("public_key_ed25519"));
        assert!(!format!("{review:?}").contains(&f.root.display().to_string()));
    }
}

#[test]
fn successful_and_failed_review_never_modify_content_mode_or_mtime() {
    let f = Fixture::new("x86_64");
    let paths = [
        f.key.clone(),
        f.root.clone(),
        f.root.join("manifest.toml"),
        f.root.join("manifest.ed25519"),
        f.root.join("dutkit"),
        f.root.join("dutkitd"),
    ];
    let snapshots: Vec<_> = paths
        .iter()
        .map(|p| {
            let m = fs::metadata(p).unwrap();
            (
                m.mode(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                if m.is_file() {
                    fs::read(p).unwrap()
                } else {
                    vec![]
                },
            )
        })
        .collect();
    plan_release(&f.root, &f.key, "x86_64").unwrap();
    assert!(plan_release(&f.root, &f.key, "aarch64").is_err());
    for (p, before) in paths.iter().zip(snapshots) {
        let m = fs::metadata(p).unwrap();
        assert_eq!(
            before,
            (
                m.mode(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                m.ctime(),
                m.ctime_nsec(),
                if m.is_file() {
                    fs::read(p).unwrap()
                } else {
                    vec![]
                }
            )
        );
    }
}

#[test]
fn tampering_and_missing_or_wrong_signature_are_denied() {
    for case in 0..8 {
        let f = Fixture::new("x86_64");
        match case {
            0 => write(
                &f.root.join("manifest.toml"),
                format!("{}\n", f.manifest).as_bytes(),
                0o600,
            ),
            1 => write(&f.root.join("manifest.ed25519"), &[0; 64], 0o600),
            2 => write(&f.root.join("manifest.ed25519"), &[0; 63], 0o600),
            3 => write(&f.root.join("manifest.ed25519"), &[0; 65], 0o600),
            4 => write(
                &f.root.join("manifest.ed25519"),
                &signed(f.manifest.as_bytes(), DOMAIN, [43; 32]),
                0o600,
            ),
            5 => write(
                &f.root.join("manifest.ed25519"),
                &signed(f.manifest.as_bytes(), b"", PUBLIC_TEST_SEED),
                0o600,
            ),
            6 => {
                let mut bytes = f.binary.clone();
                bytes[99_999] = 1;
                write(&f.root.join("dutkit"), &bytes, 0o600);
            }
            _ => write(&f.root.join("dutkitd"), &f.binary[..99_999], 0o600),
        }
        f.denied();
    }
}

#[test]
fn strict_manifest_contract_rejects_all_unapproved_fields_and_values() {
    for (from, to) in [
        ("schema_version=1", "schema_version=2"),
        ("runtime_schema=3", "runtime_schema=4"),
        ("product=\"dutkit\"", "product=\"other\""),
        ("target_os=\"debian13\"", "target_os=\"debian12\""),
        ("target_arch=\"x86_64\"", "target_arch=\"aarch64\""),
        ("target_arch=\"x86_64\"", "target_arch=\"i386\""),
        ("version=\"0.1.1\"", "version=\"01.1.1\""),
        ("version=\"0.1.1\"", "version=\"0.1.1-rc1\""),
        ("version=\"0.1.1\"", "version=\"0.1.1+build\""),
        ("version=\"0.1.1\"", "version=\"0.1\""),
        ("version=\"0.1.1\"", "version=\"0.1.4294967296\""),
        ("name=\"dutkitd\"", "name=\"dutkit\""),
        ("name=\"dutkitd\"", "name=\"../dutkitd\""),
        ("name=\"dutkitd\"", "name=\"bundle.tar\""),
        ("size_bytes=100000", "size_bytes=0"),
        ("size_bytes=100000", "size_bytes=100001"),
        ("size_bytes=100000", "size_bytes=134217729"),
        ("size_bytes=100000", "size_bytes=-1"),
        ("schema_version=1", "schema_version=1\nhook=\"forbidden\""),
        (
            "size_bytes=100000",
            "size_bytes=100000\nurl=\"https://invalid\"",
        ),
        ("schema_version=1", "schema_version=1\nschema_version=1"),
    ] {
        let mut f = Fixture::new("x86_64");
        f.manifest = f.manifest.replace(from, to);
        f.resign();
        assert!(
            plan_release(&f.root, &f.key, "x86_64").is_err(),
            "accepted mutation {to}"
        );
    }
    let mut f = Fixture::new("x86_64");
    f.manifest = f
        .manifest
        .replace(&digest(&f.binary), &digest(&f.binary).to_uppercase());
    f.resign();
    f.denied();
    let f = Fixture::new("x86_64");
    assert!(plan_release(&f.root, &f.key, "riscv64").is_err());
}

#[test]
fn trust_requires_explicit_private_strict_nonweak_canonical_public_key() {
    let public = SigningKey::from_bytes(&PUBLIC_TEST_SEED)
        .verifying_key()
        .to_bytes();
    let valid: String = public.iter().map(|b| format!("{b:02x}")).collect();
    for text in [
        String::new(),
        format!("schema_version=2\npublic_key_ed25519=\"{valid}\""),
        format!(
            "schema_version=1\npublic_key_ed25519=\"{}\"",
            valid.to_uppercase()
        ),
        format!("schema_version=1\npublic_key_ed25519=\"{valid}\"\nunknown=true"),
        format!(
            "schema_version=1\npublic_key_ed25519=\"{}\"",
            "00".repeat(32)
        ),
        format!(
            "schema_version=1\npublic_key_ed25519=\"01{}\"",
            "00".repeat(31)
        ),
        format!(
            "schema_version=1\npublic_key_ed25519=\"{}\"",
            "ff".repeat(32)
        ),
        "schema_version=1\npublic_key_ed25519=\"nothex\"".to_owned(),
    ] {
        let f = Fixture::new("x86_64");
        write(&f.key, text.as_bytes(), 0o600);
        f.denied();
    }
    let f = Fixture::new("x86_64");
    assert!(plan_release(&f.root, &f.root.join("dutkit"), "x86_64").is_err());
}

#[test]
fn elf_header_is_structurally_checked_even_when_hash_and_signature_match() {
    for (offset, value) in [(0, 0), (4, 1), (5, 2), (6, 0), (16, 1), (18, 183), (20, 0)] {
        let mut f = Fixture::new("x86_64");
        let old = digest(&f.binary);
        f.binary[offset] = value;
        f.manifest = f.manifest.replace(&old, &digest(&f.binary));
        write(&f.root.join("dutkit"), &f.binary, 0o600);
        write(&f.root.join("dutkitd"), &f.binary, 0o600);
        f.resign();
        f.denied();
    }
}

#[test]
fn extra_missing_nested_archive_and_hook_entries_are_denied() {
    for name in ["extra", "bundle.tar", "install.sh", "hooks", "nested"] {
        let f = Fixture::new("x86_64");
        if name == "nested" {
            fs::create_dir(f.root.join(name)).unwrap();
        } else {
            write(&f.root.join(name), b"not executed", 0o600);
        }
        f.denied();
    }
    let f = Fixture::new("x86_64");
    fs::remove_file(f.root.join("dutkit")).unwrap();
    f.denied();
}

#[test]
fn permissions_links_special_files_and_unsafe_ancestors_are_denied() {
    for (name, mode) in [
        ("", 0o750),
        ("", 0o1700),
        ("manifest.toml", 0o700),
        ("manifest.ed25519", 0o644),
        ("dutkit", 0o644),
        ("dutkitd", 0o1700),
    ] {
        let f = Fixture::new("x86_64");
        fs::set_permissions(f.root.join(name), fs::Permissions::from_mode(mode)).unwrap();
        f.denied();
    }
    for name in ["manifest.toml", "manifest.ed25519", "dutkit", "dutkitd"] {
        for hard in [true, false] {
            let f = Fixture::new("x86_64");
            let path = f.root.join(name);
            let outside = f.temp.path().join("outside");
            fs::rename(&path, &outside).unwrap();
            if hard {
                fs::hard_link(&outside, &path).unwrap();
            } else {
                symlink(&outside, &path).unwrap();
            }
            // Hardlinks need two names; rename alone is not a hardlink.
            f.denied();
        }
    }
    let f = Fixture::new("x86_64");
    fs::remove_file(f.root.join("dutkit")).unwrap();
    rustix::fs::mknodat(
        rustix::fs::CWD,
        f.root.join("dutkit"),
        rustix::fs::FileType::Fifo,
        rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
        0,
    )
    .unwrap();
    f.denied();
    let f = Fixture::new("x86_64");
    fs::set_permissions(f.temp.path(), fs::Permissions::from_mode(0o777)).unwrap();
    f.denied();
    let f = Fixture::new("x86_64");
    let link = f.temp.path().join("link");
    symlink(&f.root, &link).unwrap();
    assert!(plan_release(&link, &f.key, "x86_64").is_err());
    let f = Fixture::new("x86_64");
    fs::set_permissions(&f.key, fs::Permissions::from_mode(0o644)).unwrap();
    f.denied();
}

#[test]
fn oversized_inputs_are_rejected_without_reading_or_allocating_their_full_size() {
    for (name, size) in [
        ("manifest.toml", 16 * 1024 + 1),
        ("manifest.ed25519", 65),
        ("dutkit", 128 * 1024 * 1024 + 1),
        ("dutkitd", 128 * 1024 * 1024 + 1),
    ] {
        let f = Fixture::new("x86_64");
        fs::OpenOptions::new()
            .write(true)
            .open(f.root.join(name))
            .unwrap()
            .set_len(size)
            .unwrap();
        f.denied();
    }
    let f = Fixture::new("x86_64");
    fs::OpenOptions::new()
        .write(true)
        .open(&f.key)
        .unwrap()
        .set_len(4097)
        .unwrap();
    f.denied();
}

#[test]
fn errors_are_static_and_never_echo_attacker_input() {
    let f = Fixture::new("x86_64");
    write(
        &f.root.join("manifest.toml"),
        b"secret-attacker-payload",
        0o600,
    );
    let error = plan_release(&f.root, &f.key, "secret-arch").unwrap_err();
    assert!(!format!("{error} {error:?}").contains("secret"));
    assert!(!format!("{error} {error:?}").contains(&f.root.display().to_string()));
}

#[test]
fn malformed_utf8_missing_duplicate_and_extra_artifacts_are_denied() {
    let f = Fixture::new("x86_64");
    for manifest in [b"\xff".as_slice(), b"not TOML", b"schema_version=1"] {
        write(&f.root.join("manifest.toml"), manifest, 0o600);
        write(
            &f.root.join("manifest.ed25519"),
            &signed(manifest, DOMAIN, PUBLIC_TEST_SEED),
            0o600,
        );
        f.denied();
    }
    for count in [0, 1, 3] {
        let mut f = Fixture::new("x86_64");
        let header = f.manifest.split("[[artifacts]]").next().unwrap();
        let entry = format!(
            "[[artifacts]]\nname=\"dutkit\"\nsize_bytes=100000\nsha256=\"{}\"\n",
            digest(&f.binary)
        );
        f.manifest = format!("{header}{}", entry.repeat(count));
        f.resign();
        f.denied();
    }
    let mut f = Fixture::new("x86_64");
    let old = digest(&f.binary);
    f.binary.truncate(63);
    f.manifest = f
        .manifest
        .replace("size_bytes=100000", "size_bytes=63")
        .replace(&old, &digest(&f.binary));
    write(&f.root.join("dutkit"), &f.binary, 0o600);
    write(&f.root.join("dutkitd"), &f.binary, 0o600);
    f.resign();
    f.denied();
}

#[test]
fn review_digest_binds_exact_manifest_bytes_and_the_explicit_key() {
    let mut f = Fixture::new("x86_64");
    let first = plan_release(&f.root, &f.key, "x86_64").unwrap();
    f.manifest
        .push_str("\n# signed formatting is part of the candidate\n");
    f.resign();
    let second = plan_release(&f.root, &f.key, "x86_64").unwrap();
    assert_ne!(first.plan_digest, second.plan_digest);
    assert_ne!(first.manifest_sha256, second.manifest_sha256);
    assert_eq!(first.key_sha256, second.key_sha256);
    let other_seed = [43; 32];
    let other_public = SigningKey::from_bytes(&other_seed)
        .verifying_key()
        .to_bytes();
    let hex: String = other_public.iter().map(|b| format!("{b:02x}")).collect();
    write(
        &f.key,
        format!("schema_version=1\npublic_key_ed25519=\"{hex}\"\n").as_bytes(),
        0o600,
    );
    write(
        &f.root.join("manifest.ed25519"),
        &signed(f.manifest.as_bytes(), DOMAIN, other_seed),
        0o600,
    );
    let third = plan_release(&f.root, &f.key, "x86_64").unwrap();
    assert_eq!(second.manifest_sha256, third.manifest_sha256);
    assert_ne!(second.plan_digest, third.plan_digest);
    assert_eq!(third.key_sha256, digest(&other_public));
}

#[test]
fn key_links_special_nodes_and_component_symlinks_are_denied() {
    for kind in 0..4 {
        let f = Fixture::new("x86_64");
        let saved = f.temp.path().join("saved-key");
        fs::rename(&f.key, &saved).unwrap();
        match kind {
            0 => symlink(&saved, &f.key).unwrap(),
            1 => fs::hard_link(&saved, &f.key).unwrap(),
            2 => fs::create_dir(&f.key).unwrap(),
            _ => rustix::fs::mknodat(
                rustix::fs::CWD,
                &f.key,
                rustix::fs::FileType::Fifo,
                rustix::fs::Mode::RUSR | rustix::fs::Mode::WUSR,
                0,
            )
            .unwrap(),
        }
        f.denied();
    }
    let f = Fixture::new("x86_64");
    let link = f.temp.path().join("parent-link");
    symlink(f.temp.path(), &link).unwrap();
    assert!(plan_release(&link.join("bundle"), &f.key, "x86_64").is_err());
    assert!(plan_release(&f.root, &link.join("trusted-key.toml"), "x86_64").is_err());
    assert!(plan_release(&f.root.join("..").join("bundle"), &f.key, "x86_64").is_err());
}

#[test]
fn missing_bundle_is_rejected_without_creating_it() {
    let temp = tempfile::tempdir().unwrap();
    let bundle = temp.path().join("absent");
    assert!(plan_release(&bundle, &temp.path().join("key"), "x86_64").is_err());
    assert!(!bundle.exists());
}
