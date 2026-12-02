//! Local managed test/configuration files only; no service or process executor.
//! Linux descriptor anchors, bounded flat paths, immutable reviewable plans.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt, path::Path};

const MANIFEST: &str = ".dutkit-manifest.json";
const BACKUP: &str = ".dutkit-backup.json";
const PENDING: &str = ".dutkit-pending.json";
const TEMP: &str = ".dutkit-write.tmp";
const MAX_BYTES: usize = 1_048_576;
const MAX_FILES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifecycleError {
    UnsafeRoot,
    InvalidInput,
    Conflict,
    CorruptMetadata,
    StalePlan,
    Declined,
    NeedsRecovery,
    Io,
    Unsupported,
}
impl fmt::Display for LifecycleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "managed lifecycle: {self:?}")
    }
}
impl std::error::Error for LifecycleError {}
type Result<T> = std::result::Result<T, LifecycleError>;

pub struct DesiredFile {
    path: String,
    bytes: Vec<u8>,
}
impl DesiredFile {
    pub fn new(path: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            path: path.into(),
            bytes,
        }
    }
}

/// Strict local TOML configuration/test-file bundle, never a release artifact.
/// Diagnostics deliberately contain no parser context or file contents.
pub fn parse_bundle(bytes: &[u8]) -> Result<(String, Vec<DesiredFile>)> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Bundle {
        schema_version: u32,
        version: String,
        files: Vec<BundleFile>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct BundleFile {
        path: String,
        content: String,
    }
    if bytes.len() > MAX_BYTES {
        return Err(LifecycleError::InvalidInput);
    }
    let input = std::str::from_utf8(bytes).map_err(|_| LifecycleError::InvalidInput)?;
    let bundle: Bundle = toml::from_str(input).map_err(|_| LifecycleError::InvalidInput)?;
    if bundle.schema_version != 1
        || !valid_version(&bundle.version)
        || bundle.files.len() > MAX_FILES
    {
        return Err(LifecycleError::InvalidInput);
    }
    let mut names = std::collections::BTreeSet::new();
    let mut total = 0;
    let mut files = Vec::new();
    for file in bundle.files {
        total += file.content.len();
        if !valid_name(&file.path) || !names.insert(file.path.clone()) || total > MAX_BYTES / 4 {
            return Err(LifecycleError::InvalidInput);
        }
        files.push(DesiredFile::new(file.path, file.content.into_bytes()));
    }
    Ok((bundle.version, files))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    version: String,
    files: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    schema: u32,
    manifest: Manifest,
    files: BTreeMap<String, Vec<u8>>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    path: String,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u32,
    changes: Vec<Change>,
}

/// No deserialization or mutable plan fields: approval binds precisely this plan.
pub struct ManagedPlan {
    root: std::path::PathBuf,
    snapshot: String,
    changes: Vec<Change>,
    digest: String,
    recovery: bool,
}
impl ManagedPlan {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    /// Opt-in, read-only access for a local caller rendering exact config changes.
    /// None means this path is unchanged or removed. No filesystem I/O occurs.
    pub fn contents_after(&self, path: &str) -> Option<&[u8]> {
        self.changes
            .iter()
            .find(|c| c.path == path)
            .and_then(|c| c.after.as_deref())
    }
    pub fn is_noop(&self) -> bool {
        self.changes.is_empty() && !self.recovery
    }
    /// Path and before/after SHA-256, never file contents.
    pub fn review(&self) -> Vec<FileReview> {
        self.changes
            .iter()
            .map(|c| FileReview {
                path: c.path.clone(),
                before_sha256: c.before.as_deref().map(hash),
                after_sha256: c.after.as_deref().map(hash),
            })
            .collect()
    }
}
#[derive(Debug, PartialEq, Eq)]
pub struct FileReview {
    pub path: String,
    pub before_sha256: Option<String>,
    pub after_sha256: Option<String>,
}

/// Trusted in-process assertion that the exact plan was reviewed, not proof of
/// human presence. Do not expose this constructor through remote transports.
pub struct LocalApproval(String);
impl LocalApproval {
    pub fn for_plan(plan: &ManagedPlan) -> Self {
        Self(plan.digest.clone())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct ManagedStatus {
    pub version: Option<String>,
    pub owned: Vec<String>,
    pub drift: Vec<String>,
    pub needs_recovery: bool,
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_ .".contains(&b))
}
fn metadata_name(name: &str) -> bool {
    [MANIFEST, BACKUP, PENDING, TEMP].contains(&name)
}
fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 128
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-+".contains(&b))
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value).map_err(|_| LifecycleError::InvalidInput)?;
    if bytes.len() > MAX_BYTES {
        return Err(LifecycleError::InvalidInput);
    }
    Ok(bytes)
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| LifecycleError::CorruptMetadata)
}
fn validate_manifest(manifest: &Manifest) -> Result<()> {
    if manifest.schema != 1
        || !valid_version(&manifest.version)
        || manifest.files.len() > MAX_FILES
        || manifest.files.iter().any(|(p, h)| {
            !valid_name(p)
                || h.len() != 64
                || !h
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
    {
        return Err(LifecycleError::CorruptMetadata);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use rustix::{
        fs::{self, AtFlags, FileType, Mode, OFlags},
        process::geteuid,
    };
    use std::{
        fs::File,
        io::{Read, Write},
        os::fd::AsRawFd,
        path::Component,
    };

    pub(super) struct Root {
        pub file: File,
        path: std::path::PathBuf,
    }
    #[derive(Serialize)]
    struct Stamp {
        dev: u64,
        ino: u64,
        mode: u32,
        uid: u32,
        size: i64,
        mtime: i64,
        mtimens: u64,
        ctime: i64,
        ctimens: u64,
        digest: String,
    }
    pub(super) struct State {
        pub bytes: BTreeMap<String, Vec<u8>>,
        pub modes: BTreeMap<String, u32>,
        pub snapshot: String,
    }
    impl Root {
        /// Linux flock follows this retained directory open description. Drop
        /// releases it; no sidecar, unlink, root mtime change or blocking wait.
        pub fn lock_exclusive(&self) -> Result<()> {
            fs::flock(&self.file, fs::FlockOperation::NonBlockingLockExclusive)
                .map_err(|_| LifecycleError::NeedsRecovery)
        }
        pub fn open(path: &Path) -> Result<Self> {
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                std::env::current_dir()
                    .map_err(|_| LifecycleError::UnsafeRoot)?
                    .join(path)
            };
            if path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
            {
                return Err(LifecycleError::UnsafeRoot);
            }
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut fd =
                fs::open("/", flags, Mode::empty()).map_err(|_| LifecycleError::UnsafeRoot)?;
            for component in path.components() {
                if let Component::Normal(name) = component {
                    fd = fs::openat(&fd, name, flags, Mode::empty())
                        .map_err(|_| LifecycleError::UnsafeRoot)?;
                }
                let stat = fs::fstat(&fd).map_err(|_| LifecycleError::UnsafeRoot)?;
                if (stat.st_uid != 0 && stat.st_uid != geteuid().as_raw())
                    || (stat.st_mode & 0o022 != 0
                        && !(stat.st_uid == 0 && stat.st_mode & 0o1000 != 0))
                {
                    return Err(LifecycleError::UnsafeRoot);
                }
            }
            let stat = fs::fstat(&fd).map_err(|_| LifecycleError::UnsafeRoot)?;
            if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o7777 != 0o700 {
                return Err(LifecycleError::UnsafeRoot);
            }
            Ok(Self {
                file: File::from(fd),
                path,
            })
        }
        pub fn snapshot(&self) -> Result<State> {
            let root = fs::fstat(&self.file).map_err(|_| LifecycleError::Io)?;
            if root.st_uid != geteuid().as_raw() || root.st_mode & 0o7777 != 0o700 {
                return Err(LifecycleError::UnsafeRoot);
            }
            let mut stamps = BTreeMap::new();
            let mut bytes = BTreeMap::new();
            let mut modes = BTreeMap::new();
            let mut total = 0;
            // procfs refers to our retained directory descriptor, not a supplied symlink.
            let entries = std::fs::read_dir(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
                .map_err(|_| LifecycleError::Io)?;
            for entry in entries {
                let entry = entry.map_err(|_| LifecycleError::Io)?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| LifecycleError::Conflict)?;
                if stamps.len() >= MAX_FILES + 4 {
                    return Err(LifecycleError::Conflict);
                }
                let (data, stamp) = self.read(&name)?;
                modes.insert(name.clone(), stamp.mode & 0o7777);
                total += data.len();
                if total > MAX_BYTES * 8 {
                    return Err(LifecycleError::Conflict);
                }
                stamps.insert(name.clone(), stamp);
                bytes.insert(name, data);
            }
            let snapshot = hash(&encode(&(
                root.st_dev,
                root.st_ino,
                root.st_mode,
                root.st_mtime,
                root.st_mtime_nsec,
                root.st_ctime,
                root.st_ctime_nsec,
                stamps,
            ))?);
            Ok(State {
                bytes,
                modes,
                snapshot,
            })
        }
        fn read(&self, name: &str) -> Result<(Vec<u8>, Stamp)> {
            let before = fs::statat(&self.file, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|_| LifecycleError::Conflict)?;
            if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
                || before.st_uid != geteuid().as_raw()
                || before.st_nlink != 1
                || before.st_size < 0
                || before.st_size as u64 > MAX_BYTES as u64
                || (metadata_name(name) && before.st_mode & 0o7777 != 0o600)
            {
                return Err(LifecycleError::Conflict);
            }
            let fd = fs::openat(
                &self.file,
                name,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| LifecycleError::Conflict)?;
            let opened = fs::fstat(&fd).map_err(|_| LifecycleError::Io)?;
            if before.st_dev != opened.st_dev || before.st_ino != opened.st_ino {
                return Err(LifecycleError::Conflict);
            }
            let mut file = File::from(fd);
            let mut bytes = Vec::new();
            (&mut file)
                .take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| LifecycleError::Io)?;
            let after = fs::fstat(&file).map_err(|_| LifecycleError::Io)?;
            if bytes.len() > MAX_BYTES
                || bytes.len() as u64 != after.st_size as u64
                || before.st_mode != after.st_mode
                || before.st_uid != after.st_uid
                || before.st_nlink != after.st_nlink
                || before.st_size != after.st_size
                || before.st_mtime != after.st_mtime
                || before.st_mtime_nsec != after.st_mtime_nsec
                || before.st_ctime != after.st_ctime
                || before.st_ctime_nsec != after.st_ctime_nsec
            {
                return Err(LifecycleError::Conflict);
            }
            Ok((
                bytes.clone(),
                Stamp {
                    dev: after.st_dev,
                    ino: after.st_ino,
                    mode: after.st_mode,
                    uid: after.st_uid,
                    size: after.st_size,
                    mtime: after.st_mtime,
                    mtimens: after.st_mtime_nsec,
                    ctime: after.st_ctime,
                    ctimens: after.st_ctime_nsec,
                    digest: hash(&bytes),
                },
            ))
        }
        pub fn create(&self, name: &str, bytes: &[u8]) -> Result<()> {
            let fd = fs::openat(
                &self.file,
                name,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|_| LifecycleError::Io)?;
            let mut file = File::from(fd);
            fs::fchmod(&file, Mode::RUSR | Mode::WUSR).map_err(|_| LifecycleError::Io)?;
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|_| LifecycleError::Io)?;
            self.sync()
        }
        pub fn sync(&self) -> Result<()> {
            self.file.sync_all().map_err(|_| LifecycleError::Io)
        }
        pub fn remove(&self, name: &str) -> Result<()> {
            fs::unlinkat(&self.file, name, AtFlags::empty()).map_err(|_| LifecycleError::Io)?;
            self.sync()
        }
        pub fn change(&self, change: &Change) -> Result<()> {
            let current = self.snapshot()?;
            if current.bytes.get(&change.path) != change.before.as_ref() {
                return Err(LifecycleError::Conflict);
            }
            match (&change.before, &change.after) {
                (None, Some(bytes)) => self.create(&change.path, bytes),
                (Some(_), None) => self.remove(&change.path),
                (Some(_), Some(bytes)) => {
                    self.create(TEMP, bytes)?;
                    fs::renameat(&self.file, TEMP, &self.file, change.path.as_str())
                        .map_err(|_| LifecycleError::Io)?;
                    self.sync()
                }
                (None, None) => Ok(()),
            }
        }
        pub fn path(&self) -> &Path {
            &self.path
        }
    }
}

#[cfg(target_os = "linux")]
use platform::{Root, State};

#[cfg(target_os = "linux")]
fn manifest(state: &State) -> Result<Option<Manifest>> {
    let Some(bytes) = state.bytes.get(MANIFEST) else {
        return Ok(None);
    };
    let value = decode(bytes)?;
    validate_manifest(&value)?;
    Ok(Some(value))
}

#[cfg(target_os = "linux")]
fn clean(state: &State) -> Result<Option<Manifest>> {
    if state.bytes.contains_key(PENDING) || state.bytes.contains_key(TEMP) {
        return Err(LifecycleError::NeedsRecovery);
    }
    let owned = manifest(state)?;
    if let Some(bytes) = state.bytes.get(BACKUP) {
        let backup: Backup = decode(bytes)?;
        validate_manifest(&backup.manifest)?;
        if backup.schema != 1
            || backup.files.len() != backup.manifest.files.len()
            || backup
                .files
                .iter()
                .any(|(p, b)| backup.manifest.files.get(p) != Some(&hash(b)))
        {
            return Err(LifecycleError::CorruptMetadata);
        }
    }
    if let Some(m) = &owned {
        for (name, digest) in &m.files {
            if state.bytes.get(name).map(|b| hash(b)).as_ref() != Some(digest)
                || state.modes.get(name) != Some(&0o600)
            {
                return Err(LifecycleError::Conflict);
            }
        }
    }
    Ok(owned)
}

#[cfg(target_os = "linux")]
fn build_plan(
    root: &Root,
    state: &State,
    target: BTreeMap<String, Option<Vec<u8>>>,
    recovery: bool,
) -> Result<ManagedPlan> {
    // Reserve room for journal/temp throughout the application, not just at
    // the final state. Refuse an oversized union before creating anything.
    let new_names = target
        .iter()
        .filter(|(p, b)| b.is_some() && !state.bytes.contains_key(*p))
        .count();
    if state.bytes.len() + new_names > MAX_FILES + 2 {
        return Err(LifecycleError::InvalidInput);
    }
    let changes: Vec<_> = target
        .into_iter()
        .filter_map(|(path, after)| {
            let before = state.bytes.get(&path).cloned();
            (before != after).then_some(Change {
                path,
                before,
                after,
            })
        })
        .collect();
    if !recovery {
        encode(&Journal {
            schema: 1,
            changes: changes.clone(),
        })?;
    }
    let digest = hash(&encode(&(
        root.path(),
        &state.snapshot,
        &changes,
        recovery,
    ))?);
    Ok(ManagedPlan {
        root: root.path().to_owned(),
        snapshot: state.snapshot.clone(),
        changes,
        digest,
        recovery,
    })
}

/// Setup never adopts an existing unowned file, even if its contents match.
pub fn plan_setup(root: &Path, files: Vec<DesiredFile>, version: &str) -> Result<ManagedPlan> {
    plan_install(root, files, version, false)
}
pub fn plan_upgrade(root: &Path, files: Vec<DesiredFile>, version: &str) -> Result<ManagedPlan> {
    plan_install(root, files, version, true)
}

#[cfg(target_os = "linux")]
fn plan_install(
    path: &Path,
    files: Vec<DesiredFile>,
    version: &str,
    upgrade: bool,
) -> Result<ManagedPlan> {
    let root = Root::open(path)?;
    let state = root.snapshot()?;
    let previous = clean(&state)?;
    if upgrade && previous.is_none() {
        return Err(LifecycleError::Conflict);
    }
    if files.len() > MAX_FILES || !valid_version(version) {
        return Err(LifecycleError::InvalidInput);
    }
    let mut desired = BTreeMap::new();
    let mut total = 0;
    for file in files {
        total += file.bytes.len();
        if !valid_name(&file.path)
            || total > MAX_BYTES / 4
            || desired.insert(file.path, file.bytes).is_some()
        {
            return Err(LifecycleError::InvalidInput);
        }
    }
    for name in desired.keys() {
        if state.bytes.contains_key(name)
            && !previous
                .as_ref()
                .is_some_and(|p| p.files.contains_key(name))
        {
            return Err(LifecycleError::Conflict);
        }
    }
    let next = Manifest {
        schema: 1,
        version: version.to_owned(),
        files: desired.iter().map(|(p, b)| (p.clone(), hash(b))).collect(),
    };
    if !upgrade && previous.as_ref().is_some_and(|p| p != &next) {
        return Err(LifecycleError::Conflict);
    }
    let mut target: BTreeMap<_, _> = desired.into_iter().map(|(p, b)| (p, Some(b))).collect();
    if let Some(previous) = previous {
        for name in previous.files.keys() {
            target.entry(name.clone()).or_insert(None);
        }
        if upgrade && previous != next {
            let backup = Backup {
                schema: 1,
                files: previous
                    .files
                    .keys()
                    .map(|p| (p.clone(), state.bytes[p].clone()))
                    .collect(),
                manifest: previous,
            };
            target.insert(BACKUP.to_owned(), Some(encode(&backup)?));
        }
    } else if state.bytes.contains_key(BACKUP) {
        return Err(LifecycleError::Conflict);
    }
    target.insert(MANIFEST.to_owned(), Some(encode(&next)?));
    build_plan(&root, &state, target, false)
}

#[cfg(target_os = "linux")]
pub fn inspect(path: &Path) -> Result<ManagedStatus> {
    let root = Root::open(path)?;
    let state = root.snapshot()?;
    let manifest = manifest(&state)?;
    let mut drift = Vec::new();
    let mut owned = Vec::new();
    if let Some(m) = &manifest {
        for (name, digest) in &m.files {
            owned.push(name.clone());
            if state.bytes.get(name).map(|b| hash(b)).as_ref() != Some(digest)
                || state.modes.get(name) != Some(&0o600)
            {
                drift.push(name.clone());
            }
        }
    }
    Ok(ManagedStatus {
        version: manifest.map(|m| m.version),
        owned,
        drift,
        needs_recovery: state.bytes.contains_key(PENDING) || state.bytes.contains_key(TEMP),
    })
}

#[cfg(target_os = "linux")]
pub fn plan_uninstall(path: &Path) -> Result<ManagedPlan> {
    let root = Root::open(path)?;
    let state = root.snapshot()?;
    let previous = clean(&state)?;
    let mut target = BTreeMap::new();
    if let Some(previous) = previous {
        for name in previous.files.keys() {
            target.insert(name.clone(), None);
        }
        target.insert(MANIFEST.to_owned(), None);
        target.insert(BACKUP.to_owned(), None);
    }
    build_plan(&root, &state, target, false)
}

#[cfg(target_os = "linux")]
pub fn plan_rollback(path: &Path) -> Result<ManagedPlan> {
    let root = Root::open(path)?;
    let state = root.snapshot()?;
    let current = clean(&state)?.ok_or(LifecycleError::Conflict)?;
    let backup: Backup = decode(state.bytes.get(BACKUP).ok_or(LifecycleError::Conflict)?)?;
    validate_manifest(&backup.manifest)?;
    if backup.schema != 1
        || backup.files.len() != backup.manifest.files.len()
        || backup
            .files
            .iter()
            .any(|(p, b)| backup.manifest.files.get(p) != Some(&hash(b)))
    {
        return Err(LifecycleError::CorruptMetadata);
    }
    let mut target = BTreeMap::new();
    for name in current.files.keys() {
        target.insert(name.clone(), None);
    }
    for (name, bytes) in backup.files {
        if state.bytes.contains_key(&name) && !current.files.contains_key(&name) {
            return Err(LifecycleError::Conflict);
        }
        target.insert(name, Some(bytes));
    }
    target.insert(MANIFEST.to_owned(), Some(encode(&backup.manifest)?));
    target.insert(BACKUP.to_owned(), None);
    build_plan(&root, &state, target, false)
}

#[cfg(target_os = "linux")]
pub fn apply_plan(plan: &ManagedPlan, approval: Option<LocalApproval>) -> Result<()> {
    if approval.is_none_or(|a| a.0 != plan.digest) {
        return Err(LifecycleError::Declined);
    }
    let root = Root::open(&plan.root)?;
    // Both ordinary applications and recovery must exclude every live writer,
    // including the interval before journal creation and after marker removal.
    root.lock_exclusive()?;
    let state = root.snapshot()?;
    if state.snapshot != plan.snapshot {
        return Err(LifecycleError::StalePlan);
    }
    if plan.is_noop() && !plan.recovery {
        return Ok(());
    }
    if !plan.recovery {
        let journal = encode(&Journal {
            schema: 1,
            changes: plan.changes.clone(),
        })?;
        // The directory lock serializes live cooperating callers. The durable
        // marker remains after interruption; it is not itself a live lock.
        root.create(PENDING, &journal)
            .map_err(|_| LifecycleError::NeedsRecovery)?;
    }
    for change in &plan.changes {
        root.change(change)
            .map_err(|_| LifecycleError::NeedsRecovery)?;
    }
    let final_state = root.snapshot().map_err(|_| LifecycleError::NeedsRecovery)?;
    for change in &plan.changes {
        if final_state.bytes.get(&change.path) != change.after.as_ref()
            || (change.after.is_some() && final_state.modes.get(&change.path) != Some(&0o600))
        {
            return Err(LifecycleError::NeedsRecovery);
        }
    }
    root.remove(PENDING)
        .map_err(|_| LifecycleError::NeedsRecovery)
}

/// Roll back an interrupted application only when every affected path still
/// equals its recorded before or after value. Unknown bytes are never replaced.
#[cfg(target_os = "linux")]
pub fn plan_recovery(path: &Path) -> Result<ManagedPlan> {
    let root = Root::open(path)?;
    // A marker may belong to a live writer, not a crashed one. Never construct
    // recovery from its partially applied state while its directory is locked.
    root.lock_exclusive()?;
    let state = root.snapshot()?;
    let journal: Journal = decode(state.bytes.get(PENDING).ok_or(LifecycleError::Conflict)?)?;
    if journal.schema != 1 || journal.changes.len() > MAX_FILES + 2 {
        return Err(LifecycleError::CorruptMetadata);
    }
    let mut target = BTreeMap::new();
    for change in journal.changes {
        if (!valid_name(&change.path) && ![MANIFEST, BACKUP].contains(&change.path.as_str()))
            || target.contains_key(&change.path)
        {
            return Err(LifecycleError::CorruptMetadata);
        }
        let current = state.bytes.get(&change.path);
        if current.is_some() && state.modes.get(&change.path) != Some(&0o600) {
            return Err(LifecycleError::Conflict);
        }
        if current != change.before.as_ref() && current != change.after.as_ref() {
            return Err(LifecycleError::Conflict);
        }
        target.insert(change.path, change.before);
    }
    if state.bytes.contains_key(TEMP) {
        // A temporary file may be incomplete after I/O failure: operator review
        // is required rather than assuming ownership of arbitrary bytes.
        return Err(LifecycleError::NeedsRecovery);
    }
    build_plan(&root, &state, target, true)
}

#[cfg(not(target_os = "linux"))]
fn plan_install(_: &Path, _: Vec<DesiredFile>, _: &str, _: bool) -> Result<ManagedPlan> {
    Err(LifecycleError::Unsupported)
}

#[cfg(not(target_os = "linux"))]
pub fn inspect(_: &Path) -> Result<ManagedStatus> {
    Err(LifecycleError::Unsupported)
}
#[cfg(not(target_os = "linux"))]
pub fn plan_uninstall(_: &Path) -> Result<ManagedPlan> {
    Err(LifecycleError::Unsupported)
}
#[cfg(not(target_os = "linux"))]
pub fn plan_rollback(_: &Path) -> Result<ManagedPlan> {
    Err(LifecycleError::Unsupported)
}
#[cfg(not(target_os = "linux"))]
pub fn plan_recovery(_: &Path) -> Result<ManagedPlan> {
    Err(LifecycleError::Unsupported)
}
#[cfg(not(target_os = "linux"))]
pub fn apply_plan(_: &ManagedPlan, _: Option<LocalApproval>) -> Result<()> {
    Err(LifecycleError::Unsupported)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[test]
    fn interrupted_apply_requires_explicit_recovery_and_never_replays() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let plan = plan_setup(
            directory.path(),
            vec![DesiredFile::new("config", b"one".to_vec())],
            "v1",
        )
        .unwrap();
        let root = Root::open(directory.path()).unwrap();
        root.create(
            PENDING,
            &encode(&Journal {
                schema: 1,
                changes: plan.changes.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        root.change(&plan.changes[0]).unwrap();
        assert!(matches!(
            plan_uninstall(directory.path()),
            Err(LifecycleError::NeedsRecovery)
        ));
        assert!(matches!(
            apply_plan(&plan, Some(LocalApproval::for_plan(&plan))),
            Err(LifecycleError::StalePlan)
        ));
        let recovery = plan_recovery(directory.path()).unwrap();
        apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery))).unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn recovery_refuses_unknown_bytes_and_handles_unapplied_journal() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let plan = plan_setup(
            directory.path(),
            vec![DesiredFile::new("config", b"one".to_vec())],
            "v1",
        )
        .unwrap();
        let root = Root::open(directory.path()).unwrap();
        root.create(
            PENDING,
            &encode(&Journal {
                schema: 1,
                changes: plan.changes.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        root.create("config", b"foreign").unwrap();
        assert!(matches!(
            plan_recovery(directory.path()),
            Err(LifecycleError::Conflict)
        ));
        assert_eq!(
            fs::read(directory.path().join("config")).unwrap(),
            b"foreign"
        );
        root.remove("config").unwrap();
        let recovery = plan_recovery(directory.path()).unwrap();
        apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery))).unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn temporary_file_ambiguity_is_preserved_for_manual_review() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let plan = plan_setup(
            directory.path(),
            vec![DesiredFile::new("config", b"one".to_vec())],
            "v1",
        )
        .unwrap();
        let root = Root::open(directory.path()).unwrap();
        root.create(
            PENDING,
            &encode(&Journal {
                schema: 1,
                changes: plan.changes.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        root.create(TEMP, b"partial").unwrap();
        assert!(inspect(directory.path()).unwrap().needs_recovery);
        assert!(matches!(
            plan_recovery(directory.path()),
            Err(LifecycleError::NeedsRecovery)
        ));
        assert_eq!(fs::read(directory.path().join(TEMP)).unwrap(), b"partial");
        assert!(matches!(
            plan_uninstall(directory.path()),
            Err(LifecycleError::NeedsRecovery)
        ));
    }
}
