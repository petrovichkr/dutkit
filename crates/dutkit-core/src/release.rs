//! Offline, explicitly pinned release authentication. A review is not an apply
//! permit: future application must reverify inputs and inspect runtime safety.
//! No network, execution, installation, or runtime database access occurs here.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fmt, path::Path};

#[cfg(target_os = "linux")]
mod fs;
#[cfg(target_os = "linux")]
pub mod switching;

const MANIFEST_DOMAIN: &[u8] = b"DutKit release manifest v1\0";
const PLAN_DOMAIN: &[u8] = b"DutKit signed release review v1\0";
const MAX_BINARY: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseError {
    UnsafeInput,
    InvalidManifest,
    InvalidTrust,
    InvalidSignature,
    InvalidArtifact,
    InputChanged,
    UnsupportedPlatform,
}

impl fmt::Display for ReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnsafeInput => "release input unavailable or unsafe",
            Self::InvalidManifest => "release manifest invalid or unsupported",
            Self::InvalidTrust => "explicit release trust invalid or unavailable",
            Self::InvalidSignature => "release signature verification failed",
            Self::InvalidArtifact => "release artifact verification failed",
            Self::InputChanged => "release input changed during review",
            Self::UnsupportedPlatform => "release review unavailable on this platform",
        })
    }
}
impl std::error::Error for ReleaseError {}

#[derive(Debug, Serialize)]
pub struct ReleaseReview {
    pub scope: &'static str,
    pub operation: &'static str,
    pub application_available: bool,
    pub signature_verified: bool,
    /// Authenticity relative only to the caller's explicit local public key.
    pub release_authenticity_verified: bool,
    pub target_os: String,
    pub target_arch: String,
    pub version: String,
    pub runtime_schema: u32,
    pub runtime_database_inspected: bool,
    pub migration_supported: bool,
    pub installed_state_checked: bool,
    pub active_operations_checked: bool,
    pub os_compatibility_verified: bool,
    pub rollback_available: bool,
    pub trust_source: &'static str,
    pub key_sha256: String,
    pub manifest_sha256: String,
    pub artifacts: Vec<ReleaseArtifact>,
    pub plan_digest: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReleaseArtifact {
    pub name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    product: String,
    version: String,
    target_os: String,
    target_arch: String,
    runtime_schema: u32,
    artifacts: Vec<ReleaseArtifact>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustedKey {
    schema_version: u32,
    public_key_ed25519: String,
}

fn lower_hex_32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return None;
    }
    let mut result = [0; 32];
    for (out, pair) in result.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
        fn nibble(c: u8) -> u8 {
            if c <= b'9' { c - b'0' } else { c - b'a' + 10 }
        }
        *out = nibble(pair[0]) * 16 + nibble(pair[1]);
    }
    Some(result)
}

fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn canonical_version(version: &str) -> bool {
    let components: Vec<_> = version.split('.').collect();
    components.len() == 3
        && components.iter().all(|part| {
            !part.is_empty()
                && part.bytes().all(|c| c.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
                && part.parse::<u32>().is_ok()
        })
}

fn parse_manifest(bytes: &[u8], arch: &str) -> Result<Manifest, ReleaseError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ReleaseError::InvalidManifest)?;
    let mut manifest: Manifest = toml::from_str(text).map_err(|_| ReleaseError::InvalidManifest)?;
    if manifest.schema_version != 1
        || manifest.product != "dutkit"
        || !canonical_version(&manifest.version)
        || manifest.target_os != "debian13"
        || !matches!(arch, "x86_64" | "aarch64")
        || manifest.target_arch != arch
        || manifest.runtime_schema != 3
        || manifest.artifacts.len() != 2
    {
        return Err(ReleaseError::InvalidManifest);
    }
    manifest.artifacts.sort_by(|a, b| a.name.cmp(&b.name));
    for (artifact, expected) in manifest.artifacts.iter().zip(["dutkit", "dutkitd"]) {
        if artifact.name != expected
            || artifact.size_bytes < 64
            || artifact.size_bytes > MAX_BINARY
            || lower_hex_32(&artifact.sha256).is_none()
        {
            return Err(ReleaseError::InvalidManifest);
        }
    }
    Ok(manifest)
}

fn verify_signature(
    key: &[u8],
    manifest: &[u8],
    signature: &[u8],
) -> Result<[u8; 32], ReleaseError> {
    use ed25519_dalek::{Signature, VerifyingKey};
    let key: TrustedKey =
        toml::from_str(std::str::from_utf8(key).map_err(|_| ReleaseError::InvalidTrust)?)
            .map_err(|_| ReleaseError::InvalidTrust)?;
    let raw = lower_hex_32(&key.public_key_ed25519).ok_or(ReleaseError::InvalidTrust)?;
    if key.schema_version != 1 {
        return Err(ReleaseError::InvalidTrust);
    }
    let verifying = VerifyingKey::from_bytes(&raw).map_err(|_| ReleaseError::InvalidTrust)?;
    if verifying.is_weak() || verifying.to_edwards().compress().to_bytes() != raw {
        return Err(ReleaseError::InvalidTrust);
    }
    let signature = Signature::from_slice(signature).map_err(|_| ReleaseError::InvalidSignature)?;
    let mut message = Vec::with_capacity(MANIFEST_DOMAIN.len() + manifest.len());
    message.extend_from_slice(MANIFEST_DOMAIN);
    message.extend_from_slice(manifest);
    verifying
        .verify_strict(&message, &signature)
        .map_err(|_| ReleaseError::InvalidSignature)?;
    Ok(raw)
}

/// Verify an existing private four-file bundle using an explicit external pin.
/// v1 versions are canonical three-component unsigned decimal (u32), with no
/// prerelease/build suffix. ELF checking is structural, not executable health.
pub fn plan_release(
    bundle_root: &Path,
    trusted_key_file: &Path,
    target_arch: &str,
) -> Result<ReleaseReview, ReleaseError> {
    #[cfg(target_os = "linux")]
    {
        verified_bundle(bundle_root, trusted_key_file, target_arch).map(|(review, _)| review)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (bundle_root, trusted_key_file, target_arch);
        Err(ReleaseError::UnsupportedPlatform)
    }
}

#[cfg(target_os = "linux")]
fn verified_bundle(
    bundle_root: &Path,
    trusted_key_file: &Path,
    target_arch: &str,
) -> Result<(ReleaseReview, fs::Inputs), ReleaseError> {
    let mut inputs = fs::Inputs::open(bundle_root, trusted_key_file)?;
    let key = crate::protected_file::read_private_file(trusted_key_file, 4096)
        .map_err(|_| ReleaseError::InvalidTrust)?;
    inputs.check_key(&key)?;
    let manifest_bytes = inputs.small_file("manifest.toml", 16 * 1024)?;
    let signature = inputs.small_file("manifest.ed25519", 64)?;
    let raw_key = verify_signature(&key, &manifest_bytes, &signature)?;
    let manifest = parse_manifest(&manifest_bytes, target_arch)?;
    for artifact in &manifest.artifacts {
        inputs.verify_artifact(artifact, target_arch)?;
    }
    inputs.finish()?;
    let key_again = crate::protected_file::read_private_file(trusted_key_file, 4096)
        .map_err(|_| ReleaseError::InputChanged)?;
    if key_again != key {
        return Err(ReleaseError::InputChanged);
    }
    inputs.finish()?;
    let key_sha256 = hash(&raw_key);
    let manifest_sha256 = hash(&manifest_bytes);
    let mut digest = Sha256::new();
    digest.update(PLAN_DOMAIN);
    digest.update(raw_key);
    digest.update(Sha256::digest(&manifest_bytes));
    Ok((
        ReleaseReview {
            scope: "signed_release_review",
            operation: "upgrade",
            application_available: false,
            signature_verified: true,
            release_authenticity_verified: true,
            target_os: manifest.target_os,
            target_arch: manifest.target_arch,
            version: manifest.version,
            runtime_schema: manifest.runtime_schema,
            runtime_database_inspected: false,
            migration_supported: false,
            installed_state_checked: false,
            active_operations_checked: false,
            os_compatibility_verified: false,
            rollback_available: false,
            trust_source: "explicit_local_public_key",
            key_sha256,
            manifest_sha256,
            artifacts: manifest.artifacts,
            plan_digest: hex(&digest.finalize()),
        },
        inputs,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_rfc8032_vector_is_not_a_product_domain_signature() {
        // RFC 8032 section 7.1, TEST 1: public key and signature of empty input.
        let public = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let first =
            lower_hex_32("e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e06522490155")
                .unwrap();
        let last = lower_hex_32("5fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")
            .unwrap();
        let signature = [first, last].concat();
        let verifying =
            ed25519_dalek::VerifyingKey::from_bytes(&lower_hex_32(public).unwrap()).unwrap();
        verifying
            .verify_strict(
                b"",
                &ed25519_dalek::Signature::from_slice(&signature).unwrap(),
            )
            .unwrap();
        let key = format!("schema_version=1\npublic_key_ed25519=\"{public}\"\n");
        assert_eq!(
            verify_signature(key.as_bytes(), b"", &signature),
            Err(ReleaseError::InvalidSignature)
        );
    }
}
