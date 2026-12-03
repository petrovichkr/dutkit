//! Local two-release installation. This module never opens a runtime database.
use super::{ReleaseError, ReleaseReview, fs as bundle_fs, hash, lower_hex_32, verified_bundle};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat},
    process::{geteuid, getuid},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs::File,
    io::{Read, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

const STATE: &str = "active.json";
const POLICY: &str = "compatibility.json";
const PENDING: &str = "switch.pending";
const RUN: &str = "gateway.run";
const LOCK: &str = "maintenance.lock";
const PRIVATE: Mode = Mode::from_bits_truncate(0o600);
const DIRECTORY: Mode = Mode::from_bits_truncate(0o700);
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchError {
    Unsafe,
    Busy,
    Conflict,
    NeedsRecovery,
    Stale,
    Release(ReleaseError),
}

type Result<T> = std::result::Result<T, SwitchError>;

impl From<ReleaseError> for SwitchError {
    fn from(error: ReleaseError) -> Self {
        Self::Release(error)
    }
}

fn io<T>(result: std::result::Result<T, impl std::fmt::Debug>) -> Result<T> {
    result.map_err(|_| SwitchError::Unsafe)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Upgrade,
    Rollback,
    Recover,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    schema: u32,
    generation: u64,
    active: String,
    previous: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    schema: u32,
    key_sha256: String,
    baseline: String,
    candidate: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    schema: u32,
    serial: u64,
    generation: u64,
    manifest: String,
    clean: bool,
    database_identity: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u32,
    before: State,
    after: State,
    policy_sha256: String,
    run_sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    schema: u32,
    generation: u64,
    run_serial: u64,
    offline_backup_confirmed: bool,
}

fn owned(stat: &Stat, mode: u32, kind: FileType) -> bool {
    stat.st_uid == geteuid().as_raw()
        && stat.st_mode & 0o7777 == mode
        && FileType::from_raw_mode(stat.st_mode) == kind
}

fn identity(stat: &Stat) -> String {
    format!("{:x}:{:x}", stat.st_dev, stat.st_ino)
}

fn read(parent: &OwnedFd, name: &str) -> Result<(Vec<u8>, Stat)> {
    let pinned = io(fs::openat(
        parent,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ))?;
    let stat = io(fs::fstat(&pinned))?;
    if !owned(&stat, 0o600, FileType::RegularFile)
        || stat.st_nlink != 1
        || !(0..=16_384).contains(&stat.st_size)
    {
        return Err(SwitchError::Unsafe);
    }
    let file = File::from(io(fs::open(
        format!("/proc/self/fd/{}", pinned.as_raw_fd()),
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    ))?);
    let mut bytes = Vec::new();
    io((&file).take(16_385).read_to_end(&mut bytes))?;
    if bytes.len() as i64 != stat.st_size
        || !bundle_fs::same(&stat, &io(fs::fstat(&file))?)
        || !bundle_fs::same(
            &stat,
            &io(fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW))?,
        )
    {
        return Err(SwitchError::Stale);
    }
    Ok((bytes, stat))
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| SwitchError::Unsafe)
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    io(serde_json::to_vec(value))
}

fn exists(parent: &OwnedFd, name: &str) -> Result<bool> {
    match fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(_) => Ok(true),
        Err(rustix::io::Errno::NOENT) => Ok(false),
        Err(error) => io(Err(error)),
    }
}

fn create(parent: &OwnedFd, name: &str, data: &[u8]) -> Result<Stat> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut file = File::from(io(fs::openat(parent, name, flags, PRIVATE))?);
    io(fs::fchmod(&file, PRIVATE))?;
    io(file.write_all(data))?;
    io(file.sync_all())?;
    io(fs::fsync(parent))?;
    io(fs::fstat(&file))
}

fn recheck(parent: &OwnedFd, name: &str, expected: &Stat) -> Result<()> {
    let current = io(fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW))?;
    if !bundle_fs::same(expected, &current) {
        return Err(SwitchError::Stale);
    }
    Ok(())
}

fn private_dir(parent: &OwnedFd, name: &str) -> Result<OwnedFd> {
    let dir = io(fs::openat(parent, name, DIR_FLAGS, Mode::empty()))?;
    if !owned(&io(fs::fstat(&dir))?, 0o700, FileType::Directory) {
        return Err(SwitchError::Unsafe);
    }
    Ok(dir)
}

fn take_lock(parent: &OwnedFd, name: &str) -> Result<OwnedFd> {
    let pinned = io(fs::openat(
        parent,
        name,
        OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ))?;
    let stamp = io(fs::fstat(&pinned))?;
    if !owned(&stamp, 0o600, FileType::RegularFile) || stamp.st_nlink != 1 || stamp.st_size != 0 {
        return Err(SwitchError::Unsafe);
    }
    let lock = io(fs::open(
        format!("/proc/self/fd/{}", pinned.as_raw_fd()),
        OFlags::RDONLY | OFlags::CLOEXEC,
        Mode::empty(),
    ))?;
    if !bundle_fs::same(&stamp, &io(fs::fstat(&lock))?) {
        return Err(SwitchError::Stale);
    }
    fs::flock(&lock, FlockOperation::NonBlockingLockExclusive).map_err(|error| {
        if error == rustix::io::Errno::WOULDBLOCK {
            SwitchError::Busy
        } else {
            SwitchError::Unsafe
        }
    })?;
    recheck(parent, name, &stamp)?;
    Ok(lock)
}

struct Root {
    path: PathBuf,
    fd: OwnedFd,
    slots: OwnedFd,
    lock: OwnedFd,
}

impl Root {
    fn open(path: &Path) -> Result<Self> {
        if getuid() != geteuid() || geteuid().is_root() {
            return Err(SwitchError::Unsafe);
        }
        let os = io(File::open("/usr/lib/os-release"))?;
        let mut release = String::new();
        io(os.take(16_385).read_to_string(&mut release))?;
        if release.len() > 16_384
            || !release
                .lines()
                .any(|line| matches!(line, "ID=debian" | "ID=\"debian\""))
            || !release
                .lines()
                .any(|line| matches!(line, "VERSION_ID=13" | "VERSION_ID=\"13\""))
        {
            return Err(SwitchError::Unsafe);
        }
        let path = bundle_fs::absolute(path)?;
        let fd = bundle_fs::directory(&path)?;
        if !owned(&io(fs::fstat(&fd))?, 0o700, FileType::Directory) {
            return Err(SwitchError::Unsafe);
        }
        let slots = private_dir(&fd, "slots")?;
        let lock = take_lock(&fd, LOCK)?;
        let root = Self {
            path,
            fd,
            slots,
            lock,
        };
        root.attached()?;
        Ok(root)
    }

    fn attached(&self) -> Result<()> {
        let named = bundle_fs::directory(&self.path)?;
        let slots = private_dir(&named, "slots")?;
        let named_stat = io(fs::fstat(&named))?;
        if !owned(&named_stat, 0o700, FileType::Directory)
            || identity(&named_stat) != identity(&io(fs::fstat(&self.fd))?)
            || identity(&io(fs::fstat(&slots))?) != identity(&io(fs::fstat(&self.slots))?)
        {
            return Err(SwitchError::Stale);
        }
        recheck(&self.fd, LOCK, &io(fs::fstat(&self.lock))?)
    }

    fn database_identity(&self) -> Result<String> {
        let dir = private_dir(&self.fd, "runtime")?;
        let file = io(fs::statat(
            &dir,
            "runtime.sqlite",
            AtFlags::SYMLINK_NOFOLLOW,
        ))?;
        if !owned(&file, 0o600, FileType::RegularFile) || file.st_nlink != 1 || file.st_size <= 0 {
            return Err(SwitchError::Unsafe);
        }
        Ok(hash(&encode(&(
            identity(&io(fs::fstat(&dir))?),
            identity(&file),
            file.st_size,
            file.st_mtime,
            file.st_mtime_nsec,
            file.st_ctime,
            file.st_ctime_nsec,
        ))?))
    }

    fn verify(&self, digest: &str, key: &Path, policy: &Policy) -> Result<ReleaseReview> {
        self.verified_slot(digest, key, policy)
            .map(|(review, _)| review)
    }

    fn verified_slot(
        &self,
        digest: &str,
        key: &Path,
        policy: &Policy,
    ) -> Result<(ReleaseReview, bundle_fs::Inputs)> {
        if digest != policy.baseline && digest != policy.candidate {
            return Err(SwitchError::Conflict);
        }
        let fd = private_dir(&self.slots, digest)?;
        let (review, input) = verified_bundle(
            &self.path.join("slots").join(digest),
            key,
            std::env::consts::ARCH,
        )?;
        input.require_executable_pair()?;
        if review.manifest_sha256 != digest || review.key_sha256 != policy.key_sha256 {
            return Err(SwitchError::Conflict);
        }
        self.attached()?;
        recheck(&self.slots, digest, &io(fs::fstat(&fd))?)?;
        Ok((review, input))
    }
}

fn policy(bytes: &[u8]) -> Result<Policy> {
    let policy: Policy = decode(bytes)?;
    if policy.schema != 1
        || policy.baseline == policy.candidate
        || [&policy.baseline, &policy.candidate, &policy.key_sha256]
            .into_iter()
            .any(|s| lower_hex_32(s).is_none())
    {
        return Err(SwitchError::Conflict);
    }
    Ok(policy)
}

fn allowed_state(state: &State, policy: &Policy) -> bool {
    state.schema == 1
        && match (state.active.as_str(), state.previous.as_deref()) {
            (active, None) => active == policy.baseline,
            (active, Some(previous)) => active == policy.candidate && previous == policy.baseline,
        }
}

fn run_receipt(bytes: &[u8], state: &State, policy: &Policy) -> Result<Run> {
    let run: Run = decode(bytes)?;
    if run.schema != 1
        || run.serial == 0
        || run.generation > state.generation
        || (run.generation == state.generation && run.manifest != state.active)
        || (run.manifest != policy.baseline && run.manifest != policy.candidate)
    {
        return Err(SwitchError::Conflict);
    }
    Ok(run)
}

pub struct Request<'a> {
    pub installation: &'a Path,
    pub pin: &'a Path,
    pub bundle: Option<&'a Path>,
    pub backup_receipt: Option<&'a Path>,
    pub operation: Operation,
}

#[derive(Serialize)]
pub struct Review {
    pub plan_digest: String,
    pub operation: Operation,
    pub active: String,
    pub target: String,
    pub generation: u64,
    pub last_clean_run: u64,
    pub switch_required: bool,
    pub database_opened: bool,
    pub activation_verified: bool,
}

struct Checked {
    review: Review,
    state: State,
    state_stamp: Stat,
    next: State,
    policy: Policy,
    policy_bytes: Vec<u8>,
    run_bytes: Vec<u8>,
    candidate: Option<bundle_fs::Inputs>,
    pending: Option<Stat>,
    _runtime_lock: OwnedFd,
}

fn version(value: &str) -> Vec<u32> {
    value
        .split('.')
        .map(|part| part.parse().expect("verified version"))
        .collect()
}

fn check(root: &Root, request: &Request<'_>) -> Result<Checked> {
    let recovering = request.operation == Operation::Recover;
    if exists(&root.fd, PENDING)? != recovering {
        return Err(if recovering {
            SwitchError::Conflict
        } else {
            SwitchError::NeedsRecovery
        });
    }
    let (before, state_stamp) = read(&root.fd, STATE)?;
    let state: State = decode(&before)?;
    let (policy_bytes, _) = read(&root.fd, POLICY)?;
    let policy = policy(&policy_bytes)?;
    if !allowed_state(&state, &policy) {
        return Err(SwitchError::Conflict);
    }
    let active = root.verify(&state.active, request.pin, &policy)?;
    if let Some(previous) = &state.previous {
        root.verify(previous, request.pin, &policy)?;
    }
    let (run_bytes, _) = read(&root.fd, RUN)?;
    let run = run_receipt(&run_bytes, &state, &policy)?;
    if !run.clean {
        return Err(SwitchError::NeedsRecovery);
    }
    let runtime = private_dir(&root.fd, "runtime")?;
    let runtime_lock = take_lock(&runtime, "runtime.sqlite.dutkit-lock")?;
    if run.database_identity.as_deref() != Some(&root.database_identity()?) {
        return Err(SwitchError::Conflict);
    }
    let binding;
    let mut candidate = None;
    let mut pending = None;
    let mut next = state.clone();
    if recovering {
        let (bytes, stamp) = read(&root.fd, PENDING)?;
        let journal: Journal = decode(&bytes).map_err(|_| SwitchError::NeedsRecovery)?;
        if journal.schema != 1
            || !allowed_state(&journal.before, &policy)
            || !allowed_state(&journal.after, &policy)
            || journal.before.generation.checked_add(1) != Some(journal.after.generation)
            || journal.before.active == journal.after.active
            || journal.policy_sha256 != hash(&policy_bytes)
            || journal.run_sha256 != hash(&run_bytes)
            || (state != journal.before && state != journal.after)
        {
            return Err(SwitchError::NeedsRecovery);
        }
        binding = hash(&bytes);
        pending = Some(stamp);
    } else {
        let backup_path = request.backup_receipt.ok_or(SwitchError::Unsafe)?;
        let bytes = crate::protected_file::read_private_file(backup_path, 4096)
            .map_err(|_| SwitchError::Unsafe)?;
        let backup: Backup = decode(&bytes)?;
        if backup.schema != 1
            || backup.generation != state.generation
            || backup.run_serial != run.serial
            || !backup.offline_backup_confirmed
        {
            return Err(SwitchError::Conflict);
        }
        binding = hash(&bytes);
        match request.operation {
            Operation::Upgrade => {
                let source = request.bundle.ok_or(SwitchError::Unsafe)?;
                let (review, input) = verified_bundle(source, request.pin, std::env::consts::ARCH)?;
                if review.key_sha256 != policy.key_sha256
                    || review.manifest_sha256 != policy.candidate
                {
                    return Err(SwitchError::Conflict);
                }
                if state.active != review.manifest_sha256 {
                    if version(&review.version) <= version(&active.version) {
                        return Err(SwitchError::Conflict);
                    }
                    if exists(&root.slots, &policy.candidate)? {
                        return Err(SwitchError::Conflict);
                    }
                    candidate = Some(input);
                    next.previous = Some(state.active.clone());
                    next.active = review.manifest_sha256;
                }
            }
            Operation::Rollback => {
                next.active = state.previous.clone().ok_or(SwitchError::Conflict)?;
                next.previous = None;
            }
            Operation::Recover => unreachable!(),
        }
    }
    let switch_required = next.active != state.active;
    if switch_required {
        next.generation = state
            .generation
            .checked_add(1)
            .ok_or(SwitchError::Conflict)?;
        if exists(&root.fd, &format!("next-{}", next.generation))? {
            return Err(SwitchError::Conflict);
        }
    }
    root.attached()?;
    recheck(&root.fd, STATE, &state_stamp)?;
    let plan_digest = hash(&encode(&(
        "dutkit-local-release-switch-v1",
        identity(&io(fs::fstat(&root.fd))?),
        identity(&state_stamp),
        request.operation,
        &state,
        &next,
        hash(&policy_bytes),
        hash(&run_bytes),
        binding,
        candidate.is_some(),
    ))?);
    Ok(Checked {
        review: Review {
            plan_digest,
            operation: request.operation,
            active: state.active.clone(),
            target: next.active.clone(),
            generation: state.generation,
            last_clean_run: run.serial,
            switch_required,
            database_opened: false,
            activation_verified: false,
        },
        state,
        state_stamp,
        next,
        policy,
        policy_bytes,
        run_bytes,
        candidate,
        pending,
        _runtime_lock: runtime_lock,
    })
}

pub fn plan(request: &Request<'_>) -> Result<Review> {
    let root = Root::open(request.installation)?;
    Ok(check(&root, request)?.review)
}

pub fn apply(request: &Request<'_>, digest: &str) -> Result<Review> {
    let root = Root::open(request.installation)?;
    let mut checked = check(&root, request)?;
    if checked.review.plan_digest != digest {
        return Err(SwitchError::Stale);
    }
    if let Some(pending) = &checked.pending {
        finalize(&root, pending)?;
    } else if checked.review.switch_required {
        apply_switch(&root, request.pin, &mut checked).map_err(|_| SwitchError::NeedsRecovery)?;
    }
    Ok(checked.review)
}

fn finalize(root: &Root, pending: &Stat) -> Result<()> {
    root.attached()?;
    recheck(&root.fd, PENDING, pending)?;
    io(fs::fsync(&root.fd))?;
    io(fs::unlinkat(&root.fd, PENDING, AtFlags::empty()))?;
    io(fs::fsync(&root.fd))
}

fn apply_switch(root: &Root, key: &Path, checked: &mut Checked) -> Result<()> {
    let intent = Journal {
        schema: 1,
        before: checked.state.clone(),
        after: checked.next.clone(),
        policy_sha256: hash(&checked.policy_bytes),
        run_sha256: hash(&checked.run_bytes),
    };
    let name = format!("next-{}", checked.next.generation);
    if exists(&root.fd, &name)? {
        return Err(SwitchError::Conflict);
    }
    let pending = create(&root.fd, PENDING, &encode(&intent)?)?;
    if let Some(input) = &mut checked.candidate {
        io(fs::mkdirat(
            &root.slots,
            checked.next.active.as_str(),
            DIRECTORY,
        ))?;
        let slot = private_dir(&root.slots, &checked.next.active)?;
        input.copy_bundle(&slot)?;
        io(fs::fsync(&root.slots))?;
    }
    root.verify(&checked.next.active, key, &checked.policy)?;
    root.verify(&checked.state.active, key, &checked.policy)?;
    let staged = create(&root.fd, &name, &encode(&checked.next)?)?;
    root.attached()?;
    recheck(&root.fd, STATE, &checked.state_stamp)?;
    recheck(&root.fd, &name, &staged)?;
    recheck(&root.fd, PENDING, &pending)?;
    if read(&root.fd, POLICY)?.0 != checked.policy_bytes
        || read(&root.fd, RUN)?.0 != checked.run_bytes
        || decode::<Run>(&checked.run_bytes)?
            .database_identity
            .as_deref()
            != Some(&root.database_identity()?)
    {
        return Err(SwitchError::Stale);
    }
    io(fs::renameat(&root.fd, &name, &root.fd, STATE))?;
    finalize(root, &pending)
}

/// One foreground daemon invocation, with a lock held before selecting its
/// executable. A dropped or failed invocation leaves an unclean receipt.
pub struct Launch {
    root: Root,
    run: Run,
    stamp: Stat,
    executable: bundle_fs::Inputs,
}

impl Launch {
    pub fn prepare(path: &Path, key: &Path) -> Result<Self> {
        let root = Root::open(path)?;
        if exists(&root.fd, PENDING)? {
            return Err(SwitchError::NeedsRecovery);
        }
        let (before, _) = read(&root.fd, STATE)?;
        let state: State = decode(&before)?;
        let policy = policy(&read(&root.fd, POLICY)?.0)?;
        if !allowed_state(&state, &policy) {
            return Err(SwitchError::Conflict);
        }
        let (_, executable) = root.verified_slot(&state.active, key, &policy)?;
        let prior = if exists(&root.fd, RUN)? {
            let (bytes, stamp) = read(&root.fd, RUN)?;
            let run = run_receipt(&bytes, &state, &policy)?;
            if !run.clean {
                return Err(SwitchError::NeedsRecovery);
            }
            Some((run, stamp))
        } else {
            None
        };
        let serial = match &prior {
            Some((run, _)) => run.serial.checked_add(1).ok_or(SwitchError::Conflict)?,
            None => 1,
        };
        let run = Run {
            schema: 1,
            serial,
            generation: state.generation,
            manifest: state.active,
            clean: false,
            database_identity: None,
        };
        let stamp = write_run(&root, &run, prior.as_ref().map(|(_, stamp)| stamp))?;
        Ok(Self {
            root,
            run,
            stamp,
            executable,
        })
    }

    pub fn command(&self) -> Result<std::process::Command> {
        self.root.attached()?;
        let mut command = std::process::Command::new(self.executable.daemon_exec_path()?);
        let path = |name| self.root.path.join(name);
        command
            .arg("serve")
            .arg("--config")
            .arg(path("lab.toml"))
            .arg("--runtime-dir")
            .arg(path("runtime"))
            .arg("--credentials")
            .arg(path("credentials.json"))
            .arg("--mock-fixtures")
            .arg(path("fixtures.json"))
            .env_clear()
            .env("PATH", "/usr/bin:/bin");
        Ok(command)
    }

    /// Inherit the same open-file description across exec so a launcher killed
    /// while the child is alive cannot unlock maintenance.
    pub fn inherit_lock(&self) -> Result<()> {
        io(rustix::io::fcntl_setfd(
            &self.root.lock,
            rustix::io::FdFlags::empty(),
        ))
    }

    pub fn close_lock_on_exec(&self) -> Result<()> {
        io(rustix::io::fcntl_setfd(
            &self.root.lock,
            rustix::io::FdFlags::CLOEXEC,
        ))
    }

    pub fn mark_clean(mut self) -> Result<()> {
        let runtime = private_dir(&self.root.fd, "runtime")?;
        let _runtime_lock = take_lock(&runtime, "runtime.sqlite.dutkit-lock")?;
        self.run.database_identity = Some(self.root.database_identity()?);
        self.run.clean = true;
        write_run(&self.root, &self.run, Some(&self.stamp)).map(|_| ())
    }
}

fn write_run(root: &Root, run: &Run, old: Option<&Stat>) -> Result<Stat> {
    let name = format!(
        "run-{}-{}",
        run.serial,
        if run.clean { "clean" } else { "starting" }
    );
    let staged = create(&root.fd, &name, &encode(run)?)?;
    root.attached()?;
    recheck(&root.fd, &name, &staged)?;
    if let Some(old) = old {
        recheck(&root.fd, RUN, old)?;
        io(fs::renameat(&root.fd, &name, &root.fd, RUN))?;
    } else {
        io(fs::renameat_with(
            &root.fd,
            &name,
            &root.fd,
            RUN,
            RenameFlags::NOREPLACE,
        ))?;
    }
    io(fs::fsync(&root.fd))?;
    Ok(read(&root.fd, RUN)?.1)
}
