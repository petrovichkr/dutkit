//! Local managed test/configuration files only; no service or process executor.
//! Linux descriptor anchors, bounded existing directories, immutable reviewable plans.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fmt, path::Path};

const MANIFEST: &str = ".dutkit-manifest.json";
const BACKUP: &str = ".dutkit-backup.json";
const PENDING: &str = ".dutkit-pending.json";
const TEMP: &str = ".dutkit-write.tmp";
const MAX_BYTES: usize = 1_048_576;
const MAX_FILES: usize = 64;
const MAX_DEPTH: usize = 4;
const MAX_FOLDERS: usize = 16;
const MAX_ENTRIES: usize = 128;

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
    let components: Vec<_> = name.split('/').collect();
    components.len() <= MAX_DEPTH + 1
        && components.iter().all(|component| {
            !component.is_empty()
                && component.len() <= 128
                && !component.starts_with('.')
                && component
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_ .".contains(&b))
        })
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
        cell::{Cell, RefCell},
        collections::BTreeSet,
        fs::File,
        io::{Read, Write},
        os::fd::AsRawFd,
        path::Component,
    };

    pub(super) struct Root {
        pub file: File,
        locked: Cell<bool>,
        path: std::path::PathBuf,
        directories: RefCell<Option<BTreeMap<String, File>>>,
        reviewed_stamps: RefCell<Option<BTreeMap<String, Stamp>>>,
    }
    #[derive(Clone, PartialEq, Eq, Serialize)]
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
        pub directories: BTreeSet<String>,
        stamps: BTreeMap<String, Stamp>,
    }

    impl Drop for Root {
        fn drop(&mut self) {
            if self.locked.get() {
                // A concurrent fork can still hold a CLOEXEC descriptor
                // until exec. Closing only our descriptor would leave its
                // shared open-file description locked in that interval.
                let _ = fs::flock(&self.file, fs::FlockOperation::Unlock);
            }
        }
    }
    #[derive(Default)]
    struct Walk {
        stamps: BTreeMap<String, Stamp>,
        bytes: BTreeMap<String, Vec<u8>>,
        modes: BTreeMap<String, u32>,
        directories: BTreeMap<String, File>,
        total: usize,
    }
    fn directory_flags() -> OFlags {
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
    }
    fn private_directory(stat: &fs::Stat) -> bool {
        FileType::from_raw_mode(stat.st_mode) == FileType::Directory
            && stat.st_uid == geteuid().as_raw()
            && stat.st_mode & 0o7777 == 0o700
    }
    fn same_identity(before: &fs::Stat, after: &fs::Stat) -> bool {
        before.st_dev == after.st_dev
            && before.st_ino == after.st_ino
            && before.st_mode == after.st_mode
            && before.st_uid == after.st_uid
    }
    fn same_directory(before: &fs::Stat, after: &fs::Stat) -> bool {
        same_identity(before, after)
            && before.st_mtime == after.st_mtime
            && before.st_mtime_nsec == after.st_mtime_nsec
            && before.st_ctime == after.st_ctime
            && before.st_ctime_nsec == after.st_ctime_nsec
    }
    impl Stamp {
        fn new(stat: &fs::Stat, digest: String) -> Self {
            Self {
                dev: stat.st_dev,
                ino: stat.st_ino,
                mode: stat.st_mode,
                uid: stat.st_uid,
                size: stat.st_size,
                mtime: stat.st_mtime,
                mtimens: stat.st_mtime_nsec,
                ctime: stat.st_ctime,
                ctimens: stat.st_ctime_nsec,
                digest,
            }
        }
    }
    impl Root {
        /// Linux flock follows this retained directory open description. The
        /// root explicitly unlocks it on normal drop; there is no sidecar.
        pub fn lock_exclusive(&self) -> Result<()> {
            fs::flock(&self.file, fs::FlockOperation::NonBlockingLockExclusive)
                .map_err(|_| LifecycleError::NeedsRecovery)?;
            self.locked.set(true);
            Ok(())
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
                    // A private managed ancestor owns this whole bounded tree.
                    // Only lstat the reserved names; never read ancestor data
                    // or follow a marker alias while checking overlap.
                    let parent = fs::fstat(&fd).map_err(|_| LifecycleError::UnsafeRoot)?;
                    if private_directory(&parent) {
                        for marker in [MANIFEST, BACKUP, PENDING, TEMP] {
                            match fs::statat(&fd, marker, AtFlags::SYMLINK_NOFOLLOW) {
                                Err(rustix::io::Errno::NOENT) => {}
                                _ => return Err(LifecycleError::UnsafeRoot),
                            }
                        }
                    }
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
                locked: Cell::new(false),
                path,
                directories: RefCell::new(None),
                reviewed_stamps: RefCell::new(None),
            })
        }
        pub fn snapshot(&self) -> Result<State> {
            let root = fs::fstat(&self.file).map_err(|_| LifecycleError::Io)?;
            if !private_directory(&root) {
                return Err(LifecycleError::UnsafeRoot);
            }
            let mut walk = Walk::default();
            self.walk(&self.file, "", 0, root.st_dev, &mut walk)?;
            let after = fs::fstat(&self.file).map_err(|_| LifecycleError::Io)?;
            if !same_directory(&root, &after) {
                return Err(LifecycleError::Conflict);
            }
            let mut retained = self.directories.borrow_mut();
            if let Some(previous) = retained.as_ref() {
                if previous.len() != walk.directories.len() {
                    return Err(LifecycleError::Conflict);
                }
                for (name, dir) in previous {
                    let current = walk.directories.get(name).ok_or(LifecycleError::Conflict)?;
                    if !same_identity(
                        &fs::fstat(dir).map_err(|_| LifecycleError::Io)?,
                        &fs::fstat(current).map_err(|_| LifecycleError::Io)?,
                    ) {
                        return Err(LifecycleError::Conflict);
                    }
                }
            }
            let directories = walk.directories.keys().cloned().collect();
            let snapshot = hash(&encode(&(Stamp::new(&root, String::new()), &walk.stamps))?);
            // Retain every parent from the first complete snapshot for this
            // application. Later snapshots may accept our own mtime changes,
            // but must never adopt a replaced directory, even with equal bytes.
            if retained.is_none() {
                *retained = Some(walk.directories);
                *self.reviewed_stamps.borrow_mut() = Some(walk.stamps.clone());
            }
            Ok(State {
                bytes: walk.bytes,
                modes: walk.modes,
                snapshot,
                directories,
                stamps: walk.stamps,
            })
        }
        fn walk(
            &self,
            dir: &File,
            prefix: &str,
            depth: usize,
            dev: u64,
            walk: &mut Walk,
        ) -> Result<()> {
            // procfs refers to our retained directory descriptor, not a supplied symlink.
            let entries = std::fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd()))
                .map_err(|_| LifecycleError::Io)?;
            for entry in entries {
                let entry = entry.map_err(|_| LifecycleError::Io)?;
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| LifecycleError::Conflict)?;
                if walk.stamps.len() >= MAX_ENTRIES {
                    return Err(LifecycleError::Conflict);
                }
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                // Lifecycle metadata is authoritative at the root only. Never
                // traverse or adopt another managed root inside this one.
                if !prefix.is_empty() && metadata_name(&name) {
                    return Err(LifecycleError::Conflict);
                }
                let before = fs::statat(dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|_| LifecycleError::Conflict)?;
                if FileType::from_raw_mode(before.st_mode) == FileType::Directory {
                    if depth >= MAX_DEPTH
                        || walk.directories.len() >= MAX_FOLDERS
                        || !private_directory(&before)
                        || before.st_dev != dev
                        || metadata_name(&name)
                    {
                        return Err(LifecycleError::Conflict);
                    }
                    let child = File::from(
                        fs::openat(dir, name.as_str(), directory_flags(), Mode::empty())
                            .map_err(|_| LifecycleError::Conflict)?,
                    );
                    let opened = fs::fstat(&child).map_err(|_| LifecycleError::Io)?;
                    if !same_directory(&before, &opened) {
                        return Err(LifecycleError::Conflict);
                    }
                    // Reject duplicate directory identities (for example a
                    // bind-mounted alias) rather than manage one tree twice.
                    let root = fs::fstat(&self.file).map_err(|_| LifecycleError::Io)?;
                    if (opened.st_dev, opened.st_ino) == (root.st_dev, root.st_ino) {
                        return Err(LifecycleError::Conflict);
                    }
                    for other in walk.directories.values() {
                        let other = fs::fstat(other).map_err(|_| LifecycleError::Io)?;
                        if (opened.st_dev, opened.st_ino) == (other.st_dev, other.st_ino) {
                            return Err(LifecycleError::Conflict);
                        }
                    }
                    if let Some(retained) = self.directories.borrow().as_ref() {
                        let previous = retained.get(&path).ok_or(LifecycleError::Conflict)?;
                        if !same_identity(
                            &fs::fstat(previous).map_err(|_| LifecycleError::Io)?,
                            &opened,
                        ) {
                            return Err(LifecycleError::Conflict);
                        }
                    }
                    walk.stamps
                        .insert(path.clone(), Stamp::new(&opened, String::new()));
                    // Insert before recursion so the global folder bound applies
                    // to ancestors too, rather than only completed branches.
                    walk.directories.insert(
                        path.clone(),
                        child.try_clone().map_err(|_| LifecycleError::Io)?,
                    );
                    self.walk(&child, &path, depth + 1, dev, walk)?;
                    let after = fs::fstat(&child).map_err(|_| LifecycleError::Io)?;
                    let linked = fs::statat(dir, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
                        .map_err(|_| LifecycleError::Conflict)?;
                    if !same_directory(&opened, &after) || !same_directory(&after, &linked) {
                        return Err(LifecycleError::Conflict);
                    }
                } else {
                    let (data, stamp) = Self::read_at(dir, &name, &path)?;
                    walk.modes.insert(path.clone(), stamp.mode & 0o7777);
                    walk.total += data.len();
                    if walk.total > MAX_BYTES * 8 {
                        return Err(LifecycleError::Conflict);
                    }
                    walk.stamps.insert(path.clone(), stamp);
                    walk.bytes.insert(path, data);
                }
            }
            Ok(())
        }
        fn read_at(dir: &File, name: &str, path: &str) -> Result<(Vec<u8>, Stamp)> {
            let before = fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|_| LifecycleError::Conflict)?;
            if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
                || before.st_uid != geteuid().as_raw()
                || before.st_nlink != 1
                || before.st_size < 0
                || before.st_size as u64 > MAX_BYTES as u64
                || (metadata_name(path) && before.st_mode & 0o7777 != 0o600)
            {
                return Err(LifecycleError::Conflict);
            }
            let fd = fs::openat(
                dir,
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
            Ok((bytes.clone(), Stamp::new(&after, hash(&bytes))))
        }
        fn parent(&self, path: &str) -> Result<(File, String)> {
            if !valid_name(path) && !metadata_name(path) {
                return Err(LifecycleError::InvalidInput);
            }
            let mut parts: Vec<_> = path.split('/').collect();
            let leaf = parts.pop().ok_or(LifecycleError::InvalidInput)?.to_owned();
            let mut dir = self.file.try_clone().map_err(|_| LifecycleError::Io)?;
            let mut prefix = String::new();
            for component in parts {
                if !prefix.is_empty() {
                    prefix.push('/');
                }
                prefix.push_str(component);
                let child = File::from(
                    fs::openat(&dir, component, directory_flags(), Mode::empty())
                        .map_err(|_| LifecycleError::Conflict)?,
                );
                let opened = fs::fstat(&child).map_err(|_| LifecycleError::Io)?;
                let retained = self.directories.borrow();
                let previous = retained
                    .as_ref()
                    .and_then(|d| d.get(&prefix))
                    .ok_or(LifecycleError::Conflict)?;
                if !private_directory(&opened)
                    || !same_identity(
                        &fs::fstat(previous).map_err(|_| LifecycleError::Io)?,
                        &opened,
                    )
                {
                    return Err(LifecycleError::Conflict);
                }
                dir = child;
            }
            Ok((dir, leaf))
        }
        pub fn create(&self, name: &str, bytes: &[u8]) -> Result<()> {
            let (parent, leaf) = self.parent(name)?;
            let fd = fs::openat(
                &parent,
                leaf.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::RUSR | Mode::WUSR,
            )
            .map_err(|_| LifecycleError::Io)?;
            let mut file = File::from(fd);
            fs::fchmod(&file, Mode::RUSR | Mode::WUSR).map_err(|_| LifecycleError::Io)?;
            file.write_all(bytes)
                .and_then(|()| file.sync_all())
                .map_err(|_| LifecycleError::Io)?;
            parent.sync_all().map_err(|_| LifecycleError::Io)
        }
        pub fn sync(&self) -> Result<()> {
            self.file.sync_all().map_err(|_| LifecycleError::Io)
        }
        pub fn remove(&self, name: &str) -> Result<()> {
            let (parent, leaf) = self.parent(name)?;
            fs::unlinkat(&parent, leaf.as_str(), AtFlags::empty())
                .map_err(|_| LifecycleError::Io)?;
            parent.sync_all().map_err(|_| LifecycleError::Io)
        }
        pub fn change(&self, change: &Change) -> Result<()> {
            let current = self.snapshot()?;
            if current.bytes.get(&change.path) != change.before.as_ref() {
                return Err(LifecycleError::Conflict);
            }
            // Each immutable plan changes a leaf at most once. Its inode and
            // metadata must therefore still be the reviewed one before that
            // change; equal bytes alone must not adopt a foreign replacement.
            if self
                .reviewed_stamps
                .borrow()
                .as_ref()
                .and_then(|stamps| stamps.get(&change.path))
                != current.stamps.get(&change.path)
            {
                return Err(LifecycleError::Conflict);
            }
            match (&change.before, &change.after) {
                (None, Some(bytes)) => self.create(&change.path, bytes),
                (Some(_), None) => self.remove(&change.path),
                (Some(_), Some(bytes)) => {
                    self.create(TEMP, bytes)?;
                    let (parent, leaf) = self.parent(&change.path)?;
                    fs::renameat(&self.file, TEMP, &parent, leaf.as_str())
                        .map_err(|_| LifecycleError::Io)?;
                    parent.sync_all().map_err(|_| LifecycleError::Io)?;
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
    // Every parent must already exist in the reviewed tree. No operation ever
    // creates/adopts a directory, including recovery and rollback.
    for path in target.keys() {
        if (!valid_name(path) && ![MANIFEST, BACKUP].contains(&path.as_str()))
            || state.directories.contains(path)
            || path
                .rsplit_once('/')
                .is_some_and(|(parent, _)| !state.directories.contains(parent))
        {
            return Err(LifecycleError::InvalidInput);
        }
    }
    // Reserve room for journal/temp throughout the application, not just at
    // the final state. Refuse an oversized union before creating anything.
    let new_names = target
        .iter()
        .filter(|(p, b)| b.is_some() && !state.bytes.contains_key(*p))
        .count();
    let reserved = if recovery { 1 } else { 2 };
    if state.bytes.len() + state.directories.len() + new_names > MAX_ENTRIES - reserved {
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
    let journal_bytes = if !recovery {
        encode(&Journal {
            schema: 1,
            changes: changes.clone(),
        })?
        .len()
    } else {
        0
    };
    // Conservative peak: keep all old bytes, reserve each positive growth,
    // plus the journal and the largest replacement temp. Never first discover
    // an over-budget tree after writing its pending marker.
    let growth: usize = changes
        .iter()
        .map(|change| {
            change
                .after
                .as_ref()
                .map_or(0, Vec::len)
                .saturating_sub(change.before.as_ref().map_or(0, Vec::len))
        })
        .sum();
    let temporary = changes
        .iter()
        .filter(|change| change.before.is_some())
        .filter_map(|change| change.after.as_ref().map(Vec::len))
        .max()
        .unwrap_or(0);
    if state.bytes.values().map(Vec::len).sum::<usize>() + growth + journal_bytes + temporary
        > MAX_BYTES * 8
    {
        return Err(LifecycleError::InvalidInput);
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
        #[cfg(test)]
        tests::apply_boundary("pending");
    }
    for change in &plan.changes {
        root.change(change)
            .map_err(|_| LifecycleError::NeedsRecovery)?;
        #[cfg(test)]
        tests::apply_boundary(&change.path);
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
    if journal.schema != 1 || journal.changes.len() > MAX_ENTRIES - 2 {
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

    // Only the unit-test executable has this seam. Production application has
    // neither a callback nor an environment-controlled crash trigger.
    type ApplyBoundary = fn(&str);
    thread_local! {
        static APPLY_BOUNDARY: std::cell::Cell<Option<ApplyBoundary>> = const {
            std::cell::Cell::new(None)
        };
    }

    pub(super) fn apply_boundary(path: &str) {
        APPLY_BOUNDARY.with(|callback| {
            if let Some(callback) = callback.get() {
                callback(path);
            }
        });
    }

    #[test]
    fn managed_root_releases_lock_while_inherited_descriptor_remains_open() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let root = Root::open(directory.path()).unwrap();
        let inherited = root.file.try_clone().unwrap();
        root.lock_exclusive().unwrap();
        let contender = Root::open(directory.path()).unwrap();
        assert_eq!(
            contender.lock_exclusive(),
            Err(LifecycleError::NeedsRecovery)
        );
        drop(contender);
        drop(root);

        let successor = Root::open(directory.path()).unwrap();
        successor.lock_exclusive().unwrap();
        drop(inherited);
    }

    fn crash_files(version: &[u8]) -> Vec<DesiredFile> {
        ["systemd/first", "systemd/second"]
            .into_iter()
            .map(|path| DesiredFile::new(path, version.to_vec()))
            .collect()
    }

    fn crash_fixture() -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        for folder in ["systemd", "empty"] {
            fs::create_dir(directory.path().join(folder)).unwrap();
            fs::set_permissions(
                directory.path().join(folder),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }
        for path in ["foreign", "systemd/foreign"] {
            fs::write(directory.path().join(path), b"foreign\x00\xff").unwrap();
        }
        let setup = plan_setup(directory.path(), crash_files(b"v0"), "v0").unwrap();
        apply_plan(&setup, Some(LocalApproval::for_plan(&setup))).unwrap();
        let upgrade = plan_upgrade(directory.path(), crash_files(b"v1"), "v1").unwrap();
        apply_plan(&upgrade, Some(LocalApproval::for_plan(&upgrade))).unwrap();
        directory
    }

    fn crash_child(root: &Path, phase: &str) {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "lifecycle::tests::process_crash_child",
                "--test-threads=1",
            ])
            .env_clear()
            .env("DUTKIT_TEST_CRASH_ROOT", root)
            .env("DUTKIT_TEST_CRASH_PHASE", phase)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(73), "{output:?}");
        assert!(root.join(PENDING).is_file());
        assert!(!root.join(TEMP).exists());
        // The child's retained FD was not dropped by Rust. Successful flock
        // here proves the kernel released the process's live-writer lock.
        let reopened = Root::open(root).unwrap();
        reopened.lock_exclusive().unwrap();
    }

    #[test]
    fn process_crash_child() {
        let Some(phase) = std::env::var_os("DUTKIT_TEST_CRASH_PHASE") else {
            return;
        };
        let root = std::path::PathBuf::from(std::env::var_os("DUTKIT_TEST_CRASH_ROOT").unwrap());
        let plan = if phase == "recovery" {
            plan_recovery(&root).unwrap()
        } else {
            plan_upgrade(&root, crash_files(b"v2"), "v2").unwrap()
        };
        APPLY_BOUNDARY.with(|callback| {
            callback.set(Some(|path| {
                let phase = std::env::var("DUTKIT_TEST_CRASH_PHASE").unwrap();
                if (phase == "pending" && path == "pending")
                    || (phase != "pending" && path == "systemd/first")
                {
                    // Skips stack destructors, including the lock-owning Root.
                    // This is abrupt process termination, not a power-loss test.
                    std::process::exit(73);
                }
            }));
        });
        apply_plan(&plan, Some(LocalApproval::for_plan(&plan))).unwrap();
        panic!("the requested apply checkpoint was not reached");
    }

    fn assert_foreign_preserved(root: &Path) {
        for path in ["foreign", "systemd/foreign"] {
            assert_eq!(fs::read(root.join(path)).unwrap(), b"foreign\x00\xff");
        }
        for folder in ["systemd", "empty"] {
            let metadata = fs::metadata(root.join(folder)).unwrap();
            assert!(metadata.is_dir());
            assert_eq!(metadata.permissions().mode() & 0o777, 0o700);
        }
    }

    fn approved_crash_recovery(root: &Path, original: &BTreeMap<String, Vec<u8>>) {
        assert!(inspect(root).unwrap().needs_recovery);
        assert!(matches!(
            plan_uninstall(root),
            Err(LifecycleError::NeedsRecovery)
        ));
        assert!(matches!(
            plan_upgrade(root, crash_files(b"v2"), "v2"),
            Err(LifecycleError::NeedsRecovery)
        ));
        assert!(matches!(
            plan_setup(root, crash_files(b"v1"), "v1"),
            Err(LifecycleError::NeedsRecovery)
        ));
        assert!(matches!(
            plan_rollback(root),
            Err(LifecycleError::NeedsRecovery)
        ));
        let recovery = plan_recovery(root).unwrap();
        // A crash before any change (or after the last restorative change)
        // needs only marker cleanup: its file review is legitimately empty,
        // but recovery still requires exact-plan approval and is not a no-op.
        assert!(recovery.review().iter().all(|change| {
            [MANIFEST, BACKUP, "systemd/first", "systemd/second"].contains(&change.path.as_str())
        }));
        assert!(!recovery.is_noop());
        let interrupted = Root::open(root).unwrap().snapshot().unwrap().bytes;
        assert_eq!(apply_plan(&recovery, None), Err(LifecycleError::Declined));
        assert_eq!(
            Root::open(root).unwrap().snapshot().unwrap().bytes,
            interrupted
        );
        apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery))).unwrap();
        assert_eq!(
            apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery))),
            Err(LifecycleError::StalePlan)
        );
        assert_eq!(
            &Root::open(root).unwrap().snapshot().unwrap().bytes,
            original
        );
        assert!(!inspect(root).unwrap().needs_recovery);
        assert!(
            plan_setup(root, crash_files(b"v1"), "v1")
                .unwrap()
                .is_noop()
        );
        assert!(matches!(plan_recovery(root), Err(LifecycleError::Conflict)));
        assert_foreign_preserved(root);
    }

    #[test]
    fn process_crash_after_marker_and_nested_write_requires_approved_recovery() {
        for phase in ["pending", "owned"] {
            let directory = crash_fixture();
            let root = directory.path();
            let original = Root::open(root).unwrap().snapshot().unwrap().bytes;
            let backup_hash = hash(original.get(BACKUP).unwrap());
            crash_child(root, phase);
            assert_eq!(fs::read(root.join("systemd/second")).unwrap(), b"v1");
            assert_eq!(
                fs::read(root.join("systemd/first")).unwrap(),
                if phase == "pending" { b"v1" } else { b"v2" }
            );
            let marker: Journal = decode(&fs::read(root.join(PENDING)).unwrap()).unwrap();
            assert_eq!(marker.schema, 1);
            assert!(
                marker
                    .changes
                    .iter()
                    .any(|change| change.path == "systemd/first")
            );
            approved_crash_recovery(root, &original);
            assert_eq!(hash(&fs::read(root.join(BACKUP)).unwrap()), backup_hash);
        }
    }

    #[test]
    fn process_crash_during_recovery_retains_original_journal_and_backup() {
        let directory = crash_fixture();
        let root = directory.path();
        let original = Root::open(root).unwrap().snapshot().unwrap().bytes;
        crash_child(root, "owned");
        let marker = fs::read(root.join(PENDING)).unwrap();
        crash_child(root, "recovery");
        assert_eq!(fs::read(root.join(PENDING)).unwrap(), marker);
        assert_eq!(fs::read(root.join("systemd/first")).unwrap(), b"v1");
        approved_crash_recovery(root, &original);
    }

    #[test]
    fn process_crash_recovery_preserves_unknown_bytes_and_mode_drift() {
        for drift in ["bytes", "mode"] {
            let directory = crash_fixture();
            let root = directory.path();
            crash_child(root, "owned");
            let file = root.join("systemd/first");
            if drift == "bytes" {
                fs::write(&file, b"unknown\x00\xff").unwrap();
            } else {
                fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
            }
            let before = Root::open(root).unwrap().snapshot().unwrap();
            assert!(matches!(plan_recovery(root), Err(LifecycleError::Conflict)));
            assert!(matches!(
                plan_uninstall(root),
                Err(LifecycleError::NeedsRecovery)
            ));
            let after = Root::open(root).unwrap().snapshot().unwrap();
            assert_eq!(after.bytes, before.bytes);
            assert_eq!(after.modes, before.modes);
            assert!(root.join(PENDING).exists());
            assert_foreign_preserved(root);
        }
    }

    #[test]
    fn retained_parent_descriptors_reject_replacement_between_owned_writes() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let folder = directory.path().join("systemd");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let root = Root::open(directory.path()).unwrap();
        root.snapshot().unwrap();
        root.create("systemd/first", b"own").unwrap();
        // Our write legitimately changes the parent's mtime. It must not be
        // mistaken for replacement or prevent the next file operation.
        root.snapshot().unwrap();
        fs::rename(&folder, directory.path().join("original")).unwrap();
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(folder.join("first"), b"own").unwrap();
        assert_eq!(
            root.create("systemd/second", b"new"),
            Err(LifecycleError::Conflict)
        );
        assert_eq!(root.remove("systemd/first"), Err(LifecycleError::Conflict));
        assert_eq!(
            root.change(&Change {
                path: "systemd/first".into(),
                before: Some(b"own".to_vec()),
                after: Some(b"replace".to_vec()),
            }),
            Err(LifecycleError::Conflict)
        );
        assert_eq!(fs::read(folder.join("first")).unwrap(), b"own");
        assert!(!folder.join("second").exists());
        assert_eq!(
            fs::read(directory.path().join("original/first")).unwrap(),
            b"own"
        );
    }

    #[test]
    fn nested_recovery_has_entry_room_at_the_approved_union_limit() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let folder = directory.path().join("systemd");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        for n in 0..123 {
            fs::write(folder.join(format!("foreign{n}")), b"keep").unwrap();
        }
        let plan = plan_setup(
            directory.path(),
            vec![DesiredFile::new("systemd/file", b"own".to_vec())],
            "v1",
        )
        .unwrap();
        let root = Root::open(directory.path()).unwrap();
        root.snapshot().unwrap();
        root.create(
            PENDING,
            &encode(&Journal {
                schema: 1,
                changes: plan.changes.clone(),
            })
            .unwrap(),
        )
        .unwrap();
        for change in &plan.changes {
            root.change(change).unwrap();
        }
        // 123 foreign leaves + one folder + two owned/metadata leaves + marker.
        assert_eq!(root.snapshot().unwrap().bytes.len(), 126);
        let recovery = plan_recovery(directory.path()).unwrap();
        apply_plan(&recovery, Some(LocalApproval::for_plan(&recovery))).unwrap();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 123);
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn same_bytes_foreign_leaf_replacement_between_writes_is_not_adopted() {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let folder = directory.path().join("systemd");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let path = folder.join("file");
        fs::write(&path, b"one").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let root = Root::open(directory.path()).unwrap();
        root.snapshot().unwrap();
        // Keep the original inode alive: replacement cannot accidentally reuse it.
        fs::rename(&path, folder.join("original")).unwrap();
        fs::write(&path, b"one").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            root.change(&Change {
                path: "systemd/file".into(),
                before: Some(b"one".to_vec()),
                after: Some(b"two".to_vec()),
            }),
            Err(LifecycleError::Conflict)
        );
        assert_eq!(fs::read(&path).unwrap(), b"one");
        assert!(!directory.path().join(TEMP).exists());
    }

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
