use super::*;
use rustix::fs::{self, AtFlags, FlockOperation, Mode, OFlags, RenameFlags};
use std::{
    fs::File,
    io::{Read, Write},
    os::{
        fd::AsRawFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Component, Path, PathBuf},
};

mod removal;
pub(super) use removal::{RemovalSnapshot, uninstall_apply, uninstall_plan};

const MANIFEST: &str = "manifest.json";
const PENDING: &str = "pending.json";
const TEMP: &str = ".manifest.tmp";
const RETIRED: &str = "retired.json";
const ROOTS: &[&str] = &[
    "/etc/systemd/system.control",
    "/run/systemd/system.control",
    "/run/systemd/transient",
    "/run/systemd/generator.early",
    UNIT_ROOT,
    "/etc/systemd/system.attached",
    "/run/systemd/system",
    "/run/systemd/system.attached",
    "/run/systemd/generator",
    "/usr/local/lib/systemd/system",
    "/usr/lib/systemd/system",
    "/run/systemd/generator.late",
];
const FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) struct Paths {
    root: PathBuf,
    admin: u32,
    #[cfg(test)]
    key_owner: u32,
}
impl Paths {
    pub(super) fn fixed() -> Self {
        Self {
            root: PathBuf::from("/"),
            admin: 0,
            #[cfg(test)]
            key_owner: 0,
        }
    }
    fn service_owner(&self, uid: u32) -> u32 {
        #[cfg(test)]
        if self.root != Path::new("/") {
            return self.key_owner;
        }
        uid
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stamp {
    dev: u64,
    ino: u64,
    uid: u32,
    mode: u32,
    nlink: u64,
    size: u64,
    mtime: i64,
    mtime_nsec: i64,
    ctime: i64,
    ctime_nsec: i64,
    sha256: Option<String>,
}
impl Stamp {
    fn of(file: &File, contents: Option<&[u8]>) -> Result<Self> {
        let m = file.metadata().map_err(|_| OsSetupError::Preconditions)?;
        // Directory mtimes/nlink change when unrelated entries are created.
        // Pin their identity, ownership and mode, not unrelated contents.
        let directory = m.is_dir();
        Ok(Self {
            dev: m.dev(),
            ino: m.ino(),
            uid: m.uid(),
            mode: m.mode(),
            nlink: if directory { 0 } else { m.nlink() },
            size: if directory { 0 } else { m.size() },
            mtime: if directory { 0 } else { m.mtime() },
            mtime_nsec: if directory { 0 } else { m.mtime_nsec() },
            ctime: if directory { 0 } else { m.ctime() },
            ctime_nsec: if directory { 0 } else { m.ctime_nsec() },
            sha256: contents.map(hash),
        })
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(super) struct Snapshot {
    prerequisites: Vec<Stamp>,
    lookup_roots: Vec<Stamp>,
    unit: Option<Stamp>,
    state: Option<Stamp>,
    manifest: Option<Stamp>,
    retired: Option<Stamp>,
    service: ServiceObservation,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    profile_sha256: String,
    unit: Stamp,
}

struct Anchors<'a> {
    paths: &'a Paths,
    root: File,
    units: File,
    varlib: File,
    state: Option<File>,
}

impl Drop for Anchors<'_> {
    fn drop(&mut self) {
        if let Some(state) = &self.state {
            // End the lock with the transaction, even if a concurrent fork
            // has not yet closed an inherited CLOEXEC descriptor.
            let _ = fs::flock(state, FlockOperation::Unlock);
        }
    }
}

fn io<T>(result: std::result::Result<T, impl fmt::Debug>) -> Result<T> {
    result.map_err(|_| OsSetupError::Preconditions)
}

fn trusted_dir(file: &File, owner: u32) -> Result<()> {
    let m = io(file.metadata())?;
    if !m.is_dir() || m.uid() != owner || m.mode() & 0o022 != 0 {
        return Err(OsSetupError::Preconditions);
    }
    Ok(())
}
fn regular(file: &File, owner: u32, mode: u32) -> Result<()> {
    let m = io(file.metadata())?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != owner || m.mode() & 0o7777 != mode {
        return Err(OsSetupError::Conflict);
    }
    Ok(())
}
fn open_at(parent: &File, name: &str, flags: OFlags) -> Result<Option<File>> {
    match fs::openat(
        parent,
        name,
        flags | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => Ok(Some(fd.into())),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(_) => Err(OsSetupError::Preconditions),
    }
}

impl<'a> Anchors<'a> {
    fn open(paths: &'a Paths) -> Result<Self> {
        let root: File = io(fs::open(&paths.root, FLAGS, Mode::empty()))?.into();
        trusted_dir(&root, paths.admin)?;
        let mut anchors = Self {
            paths,
            units: io(root.try_clone())?,
            varlib: io(root.try_clone())?,
            root,
            state: None,
        };
        anchors.units = anchors
            .directory(UNIT_ROOT)?
            .ok_or(OsSetupError::Preconditions)?;
        anchors.varlib = anchors
            .directory("/var/lib")?
            .ok_or(OsSetupError::Preconditions)?;
        if let Some(state) = open_at(&anchors.varlib, "dutkit-os-setup", FLAGS)? {
            trusted_dir(&state, paths.admin)?;
            if io(state.metadata())?.mode() & 0o7777 != 0o700 {
                return Err(OsSetupError::Conflict);
            }
            fs::flock(&state, FlockOperation::NonBlockingLockExclusive)
                .map_err(|_| OsSetupError::NeedsRecovery)?;
            anchors.state = Some(state);
        }
        Ok(anchors)
    }

    fn directory(&self, path: &str) -> Result<Option<File>> {
        if !path.starts_with('/') {
            return Err(OsSetupError::Preconditions);
        }
        let mut dir = io(self.root.try_clone())?;
        for component in Path::new(path).components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => {
                    let name = name.to_str().ok_or(OsSetupError::Preconditions)?;
                    let Some(next) = open_at(&dir, name, FLAGS)? else {
                        return Ok(None);
                    };
                    trusted_dir(&next, self.paths.admin)?;
                    dir = next;
                }
                _ => return Err(OsSetupError::Preconditions),
            }
        }
        Ok(Some(dir))
    }

    fn trusted_file(&self, path: &str, max: u64) -> Result<(Vec<u8>, Stamp)> {
        let path = Path::new(path);
        let parent = self
            .directory(
                path.parent()
                    .and_then(Path::to_str)
                    .ok_or(OsSetupError::Preconditions)?,
            )?
            .ok_or(OsSetupError::Preconditions)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(OsSetupError::Preconditions)?;
        read_file(&parent, name, self.paths.admin, None, max)
    }

    fn key(&self, path: &str, uid: u32, private: bool) -> Result<Vec<Stamp>> {
        let owner = self.paths.service_owner(uid);
        let mut dir = io(self.root.try_clone())?;
        let root_meta = io(dir.metadata())?;
        let root_traverse = if root_meta.uid() == owner {
            0o100
        } else {
            0o001
        };
        if root_meta.mode() & root_traverse == 0 {
            return Err(OsSetupError::Preconditions);
        }
        let mut result = vec![Stamp::of(&dir, None)?];
        let mut parts = Path::new(path).components().peekable();
        if parts.next() != Some(Component::RootDir) {
            return Err(OsSetupError::Preconditions);
        }
        while let Some(component) = parts.next() {
            let Component::Normal(name) = component else {
                return Err(OsSetupError::Preconditions);
            };
            let name = name.to_str().ok_or(OsSetupError::Preconditions)?;
            let next = open_at(&dir, name, OFlags::PATH)?.ok_or(OsSetupError::Preconditions)?;
            let meta = io(next.metadata())?;
            if parts.peek().is_some() {
                let trusted_owner = meta.uid() == self.paths.admin || meta.uid() == owner;
                let writable = meta.mode() & 0o022 != 0;
                let root_sticky = meta.uid() == self.paths.admin && meta.mode() & 0o1000 != 0;
                let traverse = if meta.uid() == owner { 0o100 } else { 0o001 };
                if !meta.is_dir()
                    || !trusted_owner
                    || (writable && !root_sticky)
                    || meta.mode() & traverse == 0
                {
                    return Err(OsSetupError::Preconditions);
                }
            } else {
                let mode = meta.mode() & 0o7777;
                let allowed = (meta.uid() == owner && matches!(mode, 0o600 | 0o644))
                    || (!private && meta.uid() == self.paths.admin && mode == 0o644);
                if !meta.is_file()
                    || meta.nlink() != 1
                    || !allowed
                    || (private && (meta.uid() != owner || mode != 0o600))
                {
                    return Err(OsSetupError::Preconditions);
                }
            }
            result.push(Stamp::of(&next, None)?);
            dir = next;
        }
        if result.len() < 2 {
            return Err(OsSetupError::Preconditions);
        }
        Ok(result)
    }

    fn shadows(&self, unit: &UnitName) -> Result<Vec<Stamp>> {
        let mut observed = vec![Stamp::of(&self.root, None)?, Stamp::of(&self.varlib, None)?];
        let stem = unit
            .as_str()
            .strip_suffix(".service")
            .ok_or(OsSetupError::Preconditions)?;
        let mut dropins = vec!["service.d".to_owned(), format!("{}.d", unit.as_str())];
        for (index, _) in stem.match_indices('-') {
            dropins.push(format!("{}.service.d", &stem[..=index]));
        }
        let mut entry_budget = 32_768;
        for path in ROOTS {
            if let Some(root) = self.directory(path)? {
                observed.push(Stamp::of(&root, None)?);
                self.dependency_links(&root, unit, &mut entry_budget)?;
                if *path != UNIT_ROOT && open_at(&root, unit.as_str(), OFlags::PATH)?.is_some() {
                    return Err(OsSetupError::Conflict);
                }
                for dropin in &dropins {
                    if open_at(&root, dropin, OFlags::PATH)?.is_some() {
                        return Err(OsSetupError::Conflict);
                    }
                }
            }
        }
        if open_at(&self.units, &unit_temp(unit), OFlags::PATH)?.is_some() {
            return Err(OsSetupError::NeedsRecovery);
        }
        Ok(observed)
    }

    fn dependency_links(&self, root: &File, unit: &UnitName, budget: &mut usize) -> Result<()> {
        // A pre-existing dangling boot link or alias must not become usable as
        // a consequence of publishing our previously absent fragment.
        // Inspect metadata/link text only, never other unit-file payloads.
        for entry in io(std::fs::read_dir(format!(
            "/proc/self/fd/{}",
            root.as_raw_fd()
        )))? {
            if *budget == 0 {
                return Err(OsSetupError::Preconditions);
            }
            *budget -= 1;
            let name = io(entry)?.file_name();
            let name = name.to_str().ok_or(OsSetupError::Preconditions)?;
            if [".wants", ".requires", ".upholds"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
            {
                let directory = open_at(root, name, FLAGS)?.ok_or(OsSetupError::Preconditions)?;
                trusted_dir(&directory, self.paths.admin)?;
                if open_at(&directory, unit.as_str(), OFlags::PATH)?.is_some() {
                    return Err(OsSetupError::Conflict);
                }
            } else if name.ends_with(".service") && name != unit.as_str() {
                let Some(file) = open_at(root, name, OFlags::PATH)? else {
                    continue;
                };
                if io(file.metadata())?.file_type().is_symlink() {
                    let mut target = [0; 4097];
                    let len = io(fs::readlinkat_raw(root, name, &mut target))?;
                    if len == target.len() {
                        return Err(OsSetupError::Preconditions);
                    }
                    let target = Path::new(std::ffi::OsStr::from_bytes(&target[..len]));
                    if target.file_name() == Some(std::ffi::OsStr::new(unit.as_str())) {
                        return Err(OsSetupError::Conflict);
                    }
                }
            }
        }
        Ok(())
    }

    fn still_attached(&self) -> Result<()> {
        for (path, pinned) in [(UNIT_ROOT, &self.units), ("/var/lib", &self.varlib)] {
            let current = self.directory(path)?.ok_or(OsSetupError::NeedsRecovery)?;
            if Stamp::of(&current, None)? != Stamp::of(pinned, None)? {
                return Err(OsSetupError::NeedsRecovery);
            }
        }
        let current = open_at(&self.varlib, "dutkit-os-setup", FLAGS)?;
        match (&self.state, current) {
            (None, None) => {}
            (Some(pinned), Some(current))
                if Stamp::of(&current, None)? == Stamp::of(pinned, None)? => {}
            _ => return Err(OsSetupError::NeedsRecovery),
        }
        Ok(())
    }
}

fn read_file(
    parent: &File,
    name: &str,
    owner: u32,
    exact_mode: Option<u32>,
    max: u64,
) -> Result<(Vec<u8>, Stamp)> {
    let (pinned, before) = pin_regular(parent, name, owner, exact_mode, max)?;
    let mut file = reopen_regular(&pinned, &before)?;
    let mut bytes = Vec::new();
    io((&mut file).take(max + 1).read_to_end(&mut bytes))?;
    if bytes.len() as u64 > max
        || bytes.len() as u64 != before.size
        || Stamp::of(&file, None)? != before
    {
        return Err(OsSetupError::Preconditions);
    }
    let stamp = Stamp::of(&file, Some(&bytes))?;
    Ok((bytes, stamp))
}

fn pin_regular(
    parent: &File,
    name: &str,
    owner: u32,
    exact_mode: Option<u32>,
    max: u64,
) -> Result<(File, Stamp)> {
    // O_NONBLOCK is insufficient for devices. Inspect a NOFOLLOW O_PATH handle
    // first so FIFO/socket/device names never acquire an I/O-capable descriptor.
    let pinned = open_at(parent, name, OFlags::PATH)?.ok_or(OsSetupError::Preconditions)?;
    let meta = io(pinned.metadata())?;
    if !meta.is_file()
        || meta.uid() != owner
        || meta.nlink() != 1
        || meta.mode() & 0o022 != 0
        || meta.size() > max
        || exact_mode.is_some_and(|mode| meta.mode() & 0o7777 != mode)
    {
        return Err(OsSetupError::Conflict);
    }
    let before = Stamp::of(&pinned, None)?;
    Ok((pinned, before))
}

fn reopen_regular(pinned: &File, before: &Stamp) -> Result<File> {
    // Follow only the kernel procfs magic link for this retained, already
    // validated regular inode, NOT the original mutable pathname.
    let file: File = io(fs::open(
        format!("/proc/self/fd/{}", pinned.as_raw_fd()),
        OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ))?
    .into();
    if Stamp::of(&file, None)? != *before {
        return Err(OsSetupError::Preconditions);
    }
    Ok(file)
}

fn debian_release(anchors: &Anchors<'_>) -> Result<Stamp> {
    let (os, os_stamp) = anchors.trusted_file("/usr/lib/os-release", 16_384)?;
    let text = std::str::from_utf8(&os).map_err(|_| OsSetupError::Preconditions)?;
    let field = |key: &str| -> Option<&str> {
        let mut fields = text.lines().filter_map(|line| line.strip_prefix(key));
        let value = fields.next()?;
        if fields.next().is_some() {
            return None;
        }
        Some(value)
    };
    if !matches!(field("ID="), Some("debian" | "\"debian\"" | "'debian'"))
        || !matches!(field("VERSION_ID="), Some("13" | "\"13\"" | "'13'"))
    {
        return Err(OsSetupError::Preconditions);
    }
    Ok(os_stamp)
}

fn os_and_account(anchors: &Anchors<'_>, profile: &ComputeProfile) -> Result<Vec<Stamp>> {
    let os_stamp = debian_release(anchors)?;
    let (nss, nss_stamp) = anchors.trusted_file("/etc/nsswitch.conf", 65_536)?;
    let (passwd, passwd_stamp) = anchors.trusted_file("/etc/passwd", 1_048_576)?;
    validate_account(&nss, &passwd, &profile.user, profile.uid)?;
    // Fixed executables only, verified metadata without executing or reading them.
    let mut result = vec![os_stamp, nss_stamp, passwd_stamp];
    for path in ["/usr/bin/systemctl", "/usr/bin/dpkg-query", "/usr/bin/ssh"] {
        result.push(executable_stamp(anchors, path)?);
    }
    result.extend(anchors.key(&profile.key, profile.uid, true)?);
    result.extend(anchors.key(&profile.known_hosts, profile.uid, false)?);
    Ok(result)
}

fn executable_stamp(anchors: &Anchors<'_>, path: &str) -> Result<Stamp> {
    let parent = anchors
        .directory("/usr/bin")?
        .ok_or(OsSetupError::Preconditions)?;
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(OsSetupError::Preconditions)?;
    let file = open_at(&parent, name, OFlags::PATH)?.ok_or(OsSetupError::Preconditions)?;
    let m = io(file.metadata())?;
    if !m.is_file()
        || m.uid() != anchors.paths.admin
        || m.mode() & 0o022 != 0
        || m.mode() & 0o111 != 0o111
    {
        return Err(OsSetupError::Preconditions);
    }
    Stamp::of(&file, None)
}

fn validate_account(nss: &[u8], passwd: &[u8], user: &str, uid: u32) -> Result<()> {
    if uid == 0 || user == "root" {
        return Err(OsSetupError::Preconditions);
    }
    let nss = std::str::from_utf8(nss).map_err(|_| OsSetupError::Preconditions)?;
    // Deliberately narrow local-only policy: standard Debian "files systemd"
    // is accepted because a files match returns immediately; all custom action
    // clauses, compat, LDAP, SSS, winbind and unknown orderings are rejected.
    let mut accounts = nss
        .lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .filter_map(|line| line.strip_prefix("passwd:"));
    let policy: Vec<_> = accounts
        .next()
        .ok_or(OsSetupError::Preconditions)?
        .split_whitespace()
        .collect();
    if accounts.next().is_some() || !matches!(policy.as_slice(), ["files"] | ["files", "systemd"]) {
        return Err(OsSetupError::Preconditions);
    }
    let passwd = std::str::from_utf8(passwd).map_err(|_| OsSetupError::Preconditions)?;
    let mut matches = 0;
    for line in passwd.lines() {
        let fields: Vec<_> = line.split(':').collect();
        if fields.len() != 7 {
            return Err(OsSetupError::Preconditions);
        }
        let row_uid = fields[2]
            .parse::<u32>()
            .map_err(|_| OsSetupError::Preconditions)?;
        if fields[0] == user || row_uid == uid {
            if fields[0] != user || row_uid != uid {
                return Err(OsSetupError::Preconditions);
            }
            matches += 1;
        }
    }
    if matches != 1 {
        return Err(OsSetupError::Preconditions);
    }
    Ok(())
}

fn observe(
    anchors: &Anchors<'_>,
    profile: &ComputeProfile,
    driver: &mut impl LocalServiceDriver,
) -> Result<Snapshot> {
    let name_max = io(fs::fstatvfs(&anchors.units))?.f_namemax;
    if profile.unit.as_str().len() as u64 > name_max
        || unit_temp(&profile.unit).len() as u64 > name_max
    {
        return Err(OsSetupError::UnsupportedProfile);
    }
    let prerequisites = os_and_account(anchors, profile)?;
    let lookup_roots = anchors.shadows(&profile.unit)?;
    driver.systemd_available()?;
    for package in [
        RequiredPackage::OpensshClient,
        RequiredPackage::OpensshServer,
        RequiredPackage::Tmux,
        RequiredPackage::Systemd,
    ] {
        driver.package_installed(package)?;
    }
    let installation = observe_installation(anchors, profile)?;
    let service = observe_service(driver, profile, installation.unit.is_some())?;
    Ok(Snapshot {
        prerequisites,
        lookup_roots,
        unit: installation.unit,
        state: installation.state,
        manifest: installation.manifest,
        retired: installation.retired,
        service,
    })
}

#[derive(Clone, PartialEq, Eq, Serialize)]
struct Installation {
    unit: Option<Stamp>,
    state: Option<Stamp>,
    manifest: Option<Stamp>,
    retired: Option<Stamp>,
}

fn unit_stamp(anchors: &Anchors<'_>, profile: &ComputeProfile) -> Result<Option<Stamp>> {
    if open_at(&anchors.units, profile.unit.as_str(), OFlags::PATH)?.is_some() {
        let (_, stamp) = read_file(
            &anchors.units,
            profile.unit.as_str(),
            anchors.paths.admin,
            Some(0o644),
            65_536,
        )?;
        Ok(Some(stamp))
    } else {
        Ok(None)
    }
}

fn state_names(state: &File) -> Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for entry in io(std::fs::read_dir(format!(
        "/proc/self/fd/{}",
        state.as_raw_fd()
    )))? {
        names.push(io(entry)?.file_name());
        if names.len() > 4 {
            return Err(OsSetupError::Conflict);
        }
    }
    Ok(names)
}

fn read_manifest(
    state: &File,
    name: &str,
    owner: u32,
    profile: &ComputeProfile,
) -> Result<(Manifest, Stamp)> {
    let (bytes, stamp) = read_file(state, name, owner, Some(0o600), 16_384)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| OsSetupError::Conflict)?;
    if manifest.schema != 1
        || encode(&manifest)? != bytes
        || manifest.profile_sha256 != hash(&encode(profile)?)
        || manifest.unit.sha256.as_ref() != Some(&hash(profile.contents.as_bytes()))
    {
        return Err(OsSetupError::Conflict);
    }
    Ok((manifest, stamp))
}

fn observe_installation(anchors: &Anchors<'_>, profile: &ComputeProfile) -> Result<Installation> {
    let unit = unit_stamp(anchors, profile)?;
    let (state, manifest, retired) = if let Some(state) = &anchors.state {
        let names = state_names(state)?;
        if names.iter().any(|name| name == PENDING || name == TEMP) {
            return Err(OsSetupError::NeedsRecovery);
        }
        if names.len() != 1 {
            return Err(OsSetupError::NeedsRecovery);
        }
        let state_stamp = Some(Stamp::of(state, None)?);
        match names[0].to_str() {
            Some(MANIFEST) => {
                let (manifest, stamp) =
                    read_manifest(state, MANIFEST, anchors.paths.admin, profile)?;
                if Some(&manifest.unit) != unit.as_ref() {
                    return Err(OsSetupError::Conflict);
                }
                (state_stamp, Some(stamp), None)
            }
            Some(RETIRED) if unit.is_none() => {
                let (_, stamp) = read_manifest(state, RETIRED, anchors.paths.admin, profile)?;
                (state_stamp, None, Some(stamp))
            }
            Some(RETIRED) => return Err(OsSetupError::Conflict),
            _ => return Err(OsSetupError::NeedsRecovery),
        }
    } else {
        if unit.is_some() {
            return Err(OsSetupError::Conflict);
        }
        (None, None, None)
    };
    Ok(Installation {
        unit,
        state,
        manifest,
        retired,
    })
}

fn observe_service(
    driver: &mut impl LocalServiceDriver,
    profile: &ComputeProfile,
    installed: bool,
) -> Result<ServiceObservation> {
    let service = driver.observe(&profile.unit)?;
    match (installed, &service) {
        (false, ServiceObservation::Missing) => {}
        (true, ServiceObservation::Loaded { active, main_uid }) => {
            if (*active == ActiveState::Active && *main_uid != Some(profile.uid))
                || (*active == ActiveState::Inactive && main_uid.is_some())
            {
                return Err(OsSetupError::Preconditions);
            }
        }
        _ => return Err(OsSetupError::Conflict),
    }
    Ok(service)
}

fn recheck_prerequisites(anchors: &Anchors<'_>, plan: &OsPlan) -> Result<()> {
    anchors.still_attached()?;
    let stamps = os_and_account(anchors, &plan.profile)?;
    // daemon-reload legitimately recreates generator directories. Do not equate
    // a new root-owned generator-directory inode with prerequisite drift. Scan
    // the complete lookup roots again instead: any selected shadow, dependency
    // link or relevant drop-in still blocks before start. Permanent write/state
    // anchors remain pinned and attachment-checked above.
    anchors.shadows(&plan.profile.unit)?;
    if stamps != plan.snapshot.prerequisites {
        return Err(OsSetupError::NeedsRecovery);
    }
    Ok(())
}

pub(super) fn plan(
    profile: ComputeProfile,
    start: bool,
    driver: &mut impl LocalServiceDriver,
    paths: &Paths,
) -> Result<OsPlan> {
    let anchors = Anchors::open(paths)?;
    let snapshot = observe(&anchors, &profile, driver)?;
    let mut actions = Vec::new();
    if snapshot.unit.is_none() {
        actions.extend([OsAction::InstallUnit, OsAction::DaemonReload]);
    }
    if start
        && !matches!(
            snapshot.service,
            ServiceObservation::Loaded {
                active: ActiveState::Active,
                ..
            }
        )
    {
        actions.push(OsAction::Start);
    }
    let digest = hash(&encode(&(
        "dutkit-os-setup-v1",
        &profile,
        start,
        &snapshot,
        &actions,
    ))?);
    Ok(OsPlan {
        profile,
        start,
        actions,
        digest,
        snapshot,
    })
}

fn unit_temp(unit: &UnitName) -> String {
    // unit limit 240 keeps this basename below Linux NAME_MAX=255.
    format!(".{}.tmp", unit.as_str())
}
fn create(parent: &File, name: &str, bytes: &[u8], mode: u32) -> Result<File> {
    let fd = io(fs::openat(
        parent,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_bits_truncate(mode),
    ))?;
    let mut file = File::from(fd);
    io(fs::fchmod(&file, Mode::from_bits_truncate(mode)))?;
    io(file.write_all(bytes))?;
    io(file.sync_all())?;
    io(parent.sync_all())?;
    Ok(file)
}
fn publish(parent: &File, temp: &str, name: &str, bytes: &[u8], mode: u32) -> Result<()> {
    let file = create(parent, temp, bytes, mode)?;
    regular(&file, io(file.metadata())?.uid(), mode)?;
    io(fs::renameat_with(
        parent,
        temp,
        parent,
        name,
        RenameFlags::NOREPLACE,
    ))?;
    io(parent.sync_all())
}
fn pending_binding(state: &File, pending: &File, owner: u32) -> Result<()> {
    regular(pending, owner, 0o600)?;
    let named = open_at(state, PENDING, OFlags::PATH)?.ok_or(OsSetupError::NeedsRecovery)?;
    if Stamp::of(&named, None)? != Stamp::of(pending, None)? {
        return Err(OsSetupError::NeedsRecovery);
    }
    Ok(())
}
fn transaction_catalog(state: &File, manifest: bool) -> Result<()> {
    let mut count = 0;
    for entry in io(std::fs::read_dir(format!(
        "/proc/self/fd/{}",
        state.as_raw_fd()
    )))? {
        count += 1;
        if count > 2 {
            return Err(OsSetupError::NeedsRecovery);
        }
        let name = io(entry)?.file_name();
        if !(name == PENDING || manifest && name == MANIFEST) {
            return Err(OsSetupError::NeedsRecovery);
        }
    }
    if count != if manifest { 2 } else { 1 } {
        return Err(OsSetupError::NeedsRecovery);
    }
    Ok(())
}
fn intent(state: &File, pending: &mut File, owner: u32, effect: ServiceEffect) -> Result<()> {
    pending_binding(state, pending, owner)?;
    io(pending.write_all(b"\n"))?;
    io(pending.write_all(&encode(
        &serde_json::json!({"schema": 1, "intent": effect}),
    )?))?;
    io(pending.sync_all())
}
fn loaded(
    observation: ServiceObservation,
    profile: &ComputeProfile,
    active_required: bool,
) -> Result<()> {
    match observation {
        ServiceObservation::Loaded {
            active: ActiveState::Inactive,
            main_uid: None,
        } if !active_required => Ok(()),
        ServiceObservation::Loaded {
            active: ActiveState::Active,
            main_uid: Some(uid),
        } if uid == profile.uid => Ok(()),
        _ => Err(OsSetupError::NeedsRecovery),
    }
}

pub(super) fn apply(
    plan: &OsPlan,
    driver: &mut impl LocalServiceDriver,
    paths: &Paths,
) -> Result<()> {
    let mut anchors = Anchors::open(paths)?;
    // Lock is held from the second snapshot until the final directory fsync.
    let current = observe(&anchors, &plan.profile, driver)?;
    if current != plan.snapshot {
        return Err(OsSetupError::StalePlan);
    }
    if plan.actions.is_empty() {
        return Ok(());
    }
    if anchors.state.is_none() {
        fs::mkdirat(
            &anchors.varlib,
            "dutkit-os-setup",
            Mode::from_bits_truncate(0o700),
        )
        .map_err(|_| OsSetupError::StalePlan)?;
        io(anchors.varlib.sync_all())?;
        let state = open_at(&anchors.varlib, "dutkit-os-setup", FLAGS)?
            .ok_or(OsSetupError::NeedsRecovery)?;
        trusted_dir(&state, paths.admin)?;
        if io(state.metadata())?.mode() & 0o7777 != 0o700 {
            return Err(OsSetupError::NeedsRecovery);
        }
        fs::flock(&state, FlockOperation::NonBlockingLockExclusive)
            .map_err(|_| OsSetupError::NeedsRecovery)?;
        anchors.state = Some(state);
    }
    let state = anchors.state.as_ref().ok_or(OsSetupError::NeedsRecovery)?;
    // Every failure from this point preserves intent and blocks normal repeats.
    let mut execute = || -> Result<()> {
        let mut pending = create(
            state,
            PENDING,
            &encode(&serde_json::json!({
                "schema": 1, "plan_digest": plan.digest, "intent": "prepare",
                "unit": plan.profile.unit.as_str(),
                "unit_sha256": hash(plan.profile.contents.as_bytes()),
                "actions": plan.actions,
            }))?,
            0o600,
        )?;
        recheck_prerequisites(&anchors, plan)?;
        if let Some(expected) = &plan.snapshot.retired {
            let (_, actual) = read_manifest(state, RETIRED, paths.admin, &plan.profile)?;
            if &actual != expected {
                return Err(OsSetupError::NeedsRecovery);
            }
            io(fs::unlinkat(state, RETIRED, AtFlags::empty()))?;
            io(state.sync_all())?;
        }
        let expected_unit = if plan.actions.contains(&OsAction::InstallUnit) {
            publish(
                &anchors.units,
                &unit_temp(&plan.profile.unit),
                plan.profile.unit.as_str(),
                plan.profile.contents.as_bytes(),
                0o644,
            )?;
            let (_, stamp) = read_file(
                &anchors.units,
                plan.profile.unit.as_str(),
                paths.admin,
                Some(0o644),
                65_536,
            )?;
            recheck_prerequisites(&anchors, plan)?;
            intent(
                state,
                &mut pending,
                paths.admin,
                ServiceEffect::DaemonReload,
            )?;
            driver.effect(ServiceEffect::DaemonReload, &plan.profile.unit)?;
            stamp
        } else {
            plan.snapshot
                .unit
                .clone()
                .ok_or(OsSetupError::NeedsRecovery)?
        };
        // Reinspect fixed roots and manager state after reload and BEFORE start.
        recheck_prerequisites(&anchors, plan)?;
        let (_, before_start) = read_file(
            &anchors.units,
            plan.profile.unit.as_str(),
            paths.admin,
            Some(0o644),
            65_536,
        )?;
        if before_start != expected_unit {
            return Err(OsSetupError::NeedsRecovery);
        }
        loaded(driver.observe(&plan.profile.unit)?, &plan.profile, false)?;
        if plan.actions.contains(&OsAction::Start) {
            // External activity after approval cannot authorize a duplicate start.
            if !matches!(
                driver.observe(&plan.profile.unit)?,
                ServiceObservation::Loaded {
                    active: ActiveState::Inactive,
                    main_uid: None
                }
            ) {
                return Err(OsSetupError::NeedsRecovery);
            }
            intent(state, &mut pending, paths.admin, ServiceEffect::Start)?;
            driver.effect(ServiceEffect::Start, &plan.profile.unit)?;
            // Bounded one-shot observation, not an unbounded health wait.
            loaded(driver.observe(&plan.profile.unit)?, &plan.profile, true)?;
        }
        recheck_prerequisites(&anchors, plan)?;
        let (_, stamp) = read_file(
            &anchors.units,
            plan.profile.unit.as_str(),
            paths.admin,
            Some(0o644),
            65_536,
        )?;
        if stamp != expected_unit
            || stamp.sha256.as_ref() != Some(&hash(plan.profile.contents.as_bytes()))
        {
            return Err(OsSetupError::NeedsRecovery);
        }
        pending_binding(state, &pending, paths.admin)?;
        transaction_catalog(state, plan.snapshot.manifest.is_some())?;
        if let Some(expected) = &plan.snapshot.manifest {
            let (_, actual) = read_file(state, MANIFEST, paths.admin, Some(0o600), 16_384)?;
            if &actual != expected {
                return Err(OsSetupError::NeedsRecovery);
            }
        } else {
            let manifest = Manifest {
                schema: 1,
                profile_sha256: hash(&encode(&plan.profile)?),
                unit: stamp,
            };
            publish(state, TEMP, MANIFEST, &encode(&manifest)?, 0o600)?;
        }
        // We created this regular pending file exclusively under our retained lock.
        pending_binding(state, &pending, paths.admin)?;
        transaction_catalog(state, true)?;
        io(fs::unlinkat(state, PENDING, AtFlags::empty()))?;
        io(state.sync_all())
    };
    execute().map_err(|_| OsSetupError::NeedsRecovery)
}

#[cfg(test)]
mod tests;
