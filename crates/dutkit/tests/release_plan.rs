//! Offline release review never contacts a gateway or executes a bundle.
#![cfg(target_os = "linux")]
use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::TcpListener,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn private(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

struct Fixture {
    _root: tempfile::TempDir,
    bundle: PathBuf,
    key: PathBuf,
    signer: SigningKey,
    manifest: String,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let bundle = root.path().join("candidate");
        fs::create_dir(&bundle).unwrap();
        fs::set_permissions(&bundle, fs::Permissions::from_mode(0o700)).unwrap();
        // Public test fixture seed, never a production signing key or trust root.
        let signer = SigningKey::from_bytes(&[7; 32]);
        let public: String = signer
            .verifying_key()
            .as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let key = root.path().join("pin.toml");
        private(
            &key,
            format!("schema_version=1\npublic_key_ed25519='{public}'\n").as_bytes(),
        );
        let arch = std::env::consts::ARCH;
        let machine: u16 = match arch {
            "x86_64" => 62,
            "aarch64" => 183,
            _ => panic!("unsupported test architecture"),
        };
        // Intentionally only a recognized ELF header, not a runnable program.
        // Successful review must not attempt to execute these candidate files.
        let mut binary = vec![0u8; 128];
        binary[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        binary[16..18].copy_from_slice(&3u16.to_le_bytes());
        binary[18..20].copy_from_slice(&machine.to_le_bytes());
        binary[20..24].copy_from_slice(&1u32.to_le_bytes());
        binary[52..54].copy_from_slice(&64u16.to_le_bytes());
        let digest: String = Sha256::digest(&binary)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        for name in ["dutkit", "dutkitd"] {
            private(&bundle.join(name), &binary);
        }
        let manifest = format!(
            "schema_version=1\nproduct='dutkit'\nversion='0.1.1'\ntarget_os='debian13'\ntarget_arch='{arch}'\nruntime_schema=3\n[[artifacts]]\nname='dutkit'\nsize_bytes=128\nsha256='{digest}'\n[[artifacts]]\nname='dutkitd'\nsize_bytes=128\nsha256='{digest}'\n"
        );
        let fixture = Self {
            _root: root,
            bundle,
            key,
            signer,
            manifest,
        };
        fixture.sign(&fixture.manifest);
        fixture
    }

    fn sign(&self, manifest: &str) {
        private(&self.bundle.join("manifest.toml"), manifest.as_bytes());
        let mut message = b"DutKit release manifest v1\0".to_vec();
        message.extend_from_slice(manifest.as_bytes());
        private(
            &self.bundle.join("manifest.ed25519"),
            &self.signer.sign(&message).to_bytes(),
        );
    }

    fn cli(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_dutkit"))
            .args([
                "--output",
                "json",
                "--token-file",
                "private-must-not-be-read",
                "upgrade",
                "--plan",
                "--bundle-dir",
            ])
            .arg(&self.bundle)
            .arg("--trusted-key-file")
            .arg(&self.key)
            .env_remove("DUTKIT_TOKEN_FILE")
            .env_remove("DUTKIT_TOKEN")
            .output()
            .unwrap()
    }
}

#[test]
fn signed_upgrade_review_is_read_only_and_does_not_claim_installation_or_runtime_checks() {
    let fixture = Fixture::new();
    let before: Vec<_> = ["manifest.toml", "manifest.ed25519", "dutkit", "dutkitd"]
        .iter()
        .map(|name| fs::read(fixture.bundle.join(name)).unwrap())
        .collect();
    let output = fixture.cli();
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["ok"], true);
    let review = &envelope["data"];
    assert_eq!(review["scope"], "signed_release_review");
    assert_eq!(review["signature_verified"], true);
    assert_eq!(review["release_authenticity_verified"], true);
    assert_eq!(review["runtime_schema"], 3);
    assert_eq!(review["version"], "0.1.1");
    for flag in [
        "application_available",
        "runtime_database_inspected",
        "migration_supported",
        "installed_state_checked",
        "active_operations_checked",
        "os_compatibility_verified",
        "rollback_available",
    ] {
        assert_eq!(review[flag], false, "{flag}");
    }
    assert_eq!(review["artifacts"].as_array().unwrap().len(), 2);
    let again: Value = serde_json::from_slice(&fixture.cli().stdout).unwrap();
    assert_eq!(review["plan_digest"], again["data"]["plan_digest"]);
    assert!(
        review["plan_digest"]
            .as_str()
            .is_some_and(|s| s.len() == 64)
    );
    for (index, name) in ["manifest.toml", "manifest.ed25519", "dutkit", "dutkitd"]
        .iter()
        .enumerate()
    {
        assert_eq!(fs::read(fixture.bundle.join(name)).unwrap(), before[index]);
    }
    assert_eq!(fs::read_dir(fixture.bundle.as_path()).unwrap().count(), 4);
    assert_eq!(fs::read_dir(fixture._root.path()).unwrap().count(), 2);
}

#[test]
fn forged_and_incompatible_candidates_fail_without_echoing_input_or_repairing_it() {
    let fixture = Fixture::new();
    for manifest in [
        fixture
            .manifest
            .replace("runtime_schema=3", "runtime_schema=2"),
        fixture
            .manifest
            .replace("product='dutkit'", "product='private-product-marker'"),
        fixture
            .manifest
            .replace("target_os='debian13'", "target_os='private-os-marker'"),
        fixture
            .manifest
            .replace("version='0.1.1'", "version='private-version-marker'"),
    ] {
        fixture.sign(&manifest);
        let output = fixture.cli();
        assert_eq!(output.status.code(), Some(2));
        let error: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(error["error"]["code"], "INVALID_ARGUMENT");
        assert!(!String::from_utf8_lossy(&output.stdout).contains("marker"));
        assert!(!String::from_utf8_lossy(&output.stderr).contains("marker"));
        assert_eq!(
            fs::read(fixture.bundle.join("manifest.toml")).unwrap(),
            manifest.as_bytes()
        );
    }
    fixture.sign(&fixture.manifest);
    private(&fixture.bundle.join("manifest.ed25519"), &[0; 64]);
    assert_eq!(fixture.cli().status.code(), Some(2));
    fixture.sign(&fixture.manifest);
    private(&fixture.bundle.join("dutkitd"), b"not-the-signed-artifact");
    assert_eq!(fixture.cli().status.code(), Some(2));
}

#[test]
fn missing_bundle_is_a_safe_local_json_error_without_gateway_access() {
    let directory = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["--output", "json", "--endpoint"])
        .arg(format!("http://{}", listener.local_addr().unwrap()))
        .args(["upgrade", "--plan", "--bundle-dir"])
        .arg(directory.path().join("private-missing-candidate"))
        .arg("--trusted-key-file")
        .arg(directory.path().join("private-missing-pin.toml"))
        .env_remove("DUTKIT_TOKEN_FILE")
        .env_remove("DUTKIT_TOKEN")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&output.stdout)
        .expect("recognized local upgrade command must emit JSON");
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"]["code"], "INVALID_ARGUMENT");
    assert_eq!(error["error"]["retryable"], false);
    for stream in [&output.stdout, &output.stderr] {
        let text = String::from_utf8_lossy(stream);
        assert!(!text.contains("private-missing"));
    }
    assert!(listener.accept().is_err());
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn release_review_requires_plan_and_rejects_apply_download_and_database_controls() {
    let help = Command::new(env!("CARGO_BIN_EXE_dutkit"))
        .args(["upgrade", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    for flag in [
        None,
        Some("--apply"),
        Some("--yes"),
        Some("--url"),
        Some("--db"),
        Some("--migrate"),
    ] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dutkit"));
        command.args([
            "upgrade",
            "--bundle-dir",
            "missing-bundle",
            "--trusted-key-file",
            "missing-pin.toml",
        ]);
        if let Some(flag) = flag {
            command.args(["--plan", flag]);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}
