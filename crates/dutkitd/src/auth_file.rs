//! Protected-file personal bearer credentials for the local mock PoC.
//!
//! These are source-level provisioning APIs, not transport or CLI handlers.
//! File I/O/reload is blocking and must run off an async executor. Callers must
//! persist edits using protected atomic replacement, then explicitly reload.
use crate::{
    auth::{AuthError, Authenticator, Credential, CredentialAuthority},
    protected_file::read_private_file,
};
use dutkit_core::policy::Role;
use dutkit_protocol::Id;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fmt,
    path::{Path, PathBuf},
    sync::Mutex,
};

pub const MAX_CREDENTIAL_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_CREDENTIALS: usize = 4096;

/// No operator role exists in the remote credential schema.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BearerRole {
    Observer,
    Tester,
}

impl From<BearerRole> for Role {
    fn from(role: BearerRole) -> Self {
        match role {
            BearerRole::Observer => Self::Observer,
            BearerRole::Tester => Self::Tester,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialRecord {
    pub credential_id: Id,
    pub principal: Id,
    pub role: BearerRole,
    /// Lowercase hex SHA-256 of the decoded 32-byte bearer, not its hex text.
    pub sha256: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialFile {
    pub schema_version: u32,
    pub credentials: Vec<CredentialRecord>,
}

impl Default for CredentialFile {
    fn default() -> Self {
        Self {
            schema_version: 1,
            credentials: Vec::new(),
        }
    }
}

/// Deliberately excludes parser details, paths, input bytes and OS messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialFileError {
    PrivateFile,
    InvalidSchema,
    InvalidRecord,
    DuplicateCredential,
    RandomUnavailable,
    Unavailable,
}

impl fmt::Display for CredentialFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PrivateFile => "credential file is unavailable or not private",
            Self::InvalidSchema => "invalid credential file schema",
            Self::InvalidRecord => "invalid credential record",
            Self::DuplicateCredential => "duplicate credential identifier or digest",
            Self::RandomUnavailable => "secure random source unavailable",
            Self::Unavailable => "credential authority unavailable",
        })
    }
}
impl std::error::Error for CredentialFileError {}

/// Not serializable or cloneable. Only explicit exposure returns secret text.
pub struct IssuedBearer(String);
impl IssuedBearer {
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl CredentialFile {
    pub fn parse(bytes: &[u8]) -> Result<Self, CredentialFileError> {
        if bytes.len() > MAX_CREDENTIAL_FILE_BYTES {
            return Err(CredentialFileError::InvalidSchema);
        }
        let file: Self =
            serde_json::from_slice(bytes).map_err(|_| CredentialFileError::InvalidSchema)?;
        file.validate()?;
        Ok(file)
    }

    pub fn read(path: &Path) -> Result<Self, CredentialFileError> {
        let bytes = read_private_file(path, MAX_CREDENTIAL_FILE_BYTES)
            .map_err(|_| CredentialFileError::PrivateFile)?;
        Self::parse(&bytes)
    }

    pub fn to_json(&self) -> Result<Vec<u8>, CredentialFileError> {
        self.validate()?;
        let bytes =
            serde_json::to_vec_pretty(self).map_err(|_| CredentialFileError::InvalidSchema)?;
        if bytes.len() > MAX_CREDENTIAL_FILE_BYTES {
            return Err(CredentialFileError::InvalidSchema);
        }
        Ok(bytes)
    }

    pub fn validate(&self) -> Result<(), CredentialFileError> {
        if self.schema_version != 1 || self.credentials.len() > MAX_CREDENTIALS {
            return Err(CredentialFileError::InvalidSchema);
        }
        let mut ids = HashSet::new();
        let mut digests = HashSet::new();
        for record in &self.credentials {
            let digest = decode_hex(&record.sha256).ok_or(CredentialFileError::InvalidRecord)?;
            if !ids.insert(record.credential_id.clone()) || !digests.insert(digest) {
                return Err(CredentialFileError::DuplicateCredential);
            }
        }
        Ok(())
    }

    /// Explicit local issuance. This only edits the in-memory file; it does not
    /// change a running authority until the caller persists and reloads it.
    pub fn issue(
        &mut self,
        credential_id: Id,
        principal: Id,
        role: BearerRole,
    ) -> Result<IssuedBearer, CredentialFileError> {
        self.validate()?;
        if self
            .credentials
            .iter()
            .any(|entry| entry.credential_id == credential_id)
        {
            return Err(CredentialFileError::DuplicateCredential);
        }
        if self.credentials.len() == MAX_CREDENTIALS {
            return Err(CredentialFileError::InvalidSchema);
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| CredentialFileError::RandomUnavailable)?;
        let digest = hex(&Sha256::digest(random));
        if self.credentials.iter().any(|entry| entry.sha256 == digest) {
            return Err(CredentialFileError::DuplicateCredential);
        }
        self.credentials.push(CredentialRecord {
            credential_id,
            principal,
            role,
            sha256: digest,
        });
        Ok(IssuedBearer(hex(&random)))
    }

    /// Explicit local revocation; returns whether the identifier existed.
    pub fn revoke(&mut self, credential_id: &Id) -> Result<bool, CredentialFileError> {
        self.validate()?;
        let before = self.credentials.len();
        self.credentials
            .retain(|entry| &entry.credential_id != credential_id);
        Ok(before != self.credentials.len())
    }
}

/// Trusted control only. Never hand this provider to a request handler.
pub struct FileCredentialProvider {
    path: PathBuf,
    authority: CredentialAuthority,
    reload_lock: Mutex<()>,
}

/// Cloneable bearer lookup without issuance, mutation or file-control powers.
#[derive(Clone)]
pub struct BearerResolver(Authenticator);

impl FileCredentialProvider {
    pub fn load(path: impl Into<PathBuf>) -> Result<Self, CredentialFileError> {
        let provider = Self {
            path: path.into(),
            authority: CredentialAuthority::new(),
            reload_lock: Mutex::new(()),
        };
        provider.reload()?;
        Ok(provider)
    }

    pub fn resolver(&self) -> BearerResolver {
        BearerResolver(self.authority.authenticator())
    }

    pub fn authenticator(&self) -> Authenticator {
        self.authority.authenticator()
    }

    /// Validate first; unchanged active snapshots use only an authority read
    /// lock, while changes reconcile in one write lock. Any failed reload
    /// clears/suspends the authority, including held clients/tickets.
    /// Already dispatched operations finish before that suspension completes.
    pub fn reload(&self) -> Result<(), CredentialFileError> {
        let _reload = self.reload_lock.lock().map_err(|_| {
            self.authority.suspend();
            CredentialFileError::Unavailable
        })?;
        let result = (|| {
            let file = CredentialFile::read(&self.path)?;
            let records = file
                .credentials
                .iter()
                .map(|record| {
                    Ok((
                        record.credential_id.clone(),
                        record.principal.clone(),
                        record.role.into(),
                        decode_hex(&record.sha256).ok_or(CredentialFileError::InvalidRecord)?,
                    ))
                })
                .collect::<Result<Vec<_>, CredentialFileError>>()?;
            self.authority
                .reconcile_file(&records)
                .map_err(|_| CredentialFileError::Unavailable)
        })();
        if result.is_err() {
            self.authority.suspend();
        }
        result
    }
}

impl BearerResolver {
    pub fn resolve(&self, bearer: &str) -> Result<Credential, AuthError> {
        let bytes = decode_hex(bearer).ok_or(AuthError::Unauthorized)?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        self.0.resolve_digest(&digest)
    }
}

fn decode_hex(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut result = [0u8; 32];
    for (out, pair) in result.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
        let nibble = |byte| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        *out = nibble(pair[0])? * 16 + nibble(pair[1])?;
    }
    Some(result)
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(DIGITS[(byte >> 4) as usize] as char);
        result.push(DIGITS[(byte & 15) as usize] as char);
    }
    result
}

macro_rules! redacted_debug {
    ($($name:ident),+ $(,)?) => {$ (
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "([REDACTED])"))
            }
        }
    )+};
}
redacted_debug!(
    IssuedBearer,
    CredentialRecord,
    CredentialFile,
    FileCredentialProvider,
    BearerResolver
);
