//! Descriptor-anchored, bounded, read-only Linux bundle input.
use super::{MAX_BINARY, ReleaseArtifact, ReleaseError};
use rustix::{
    fd::OwnedFd,
    fs::{AtFlags, Dir, FileType, Mode, OFlags, Stat, fstat, open, openat, statat},
    process::geteuid,
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::fd::AsRawFd,
    path::{Component, Path, PathBuf},
};

const NAMES: [&str; 4] = ["manifest.toml", "manifest.ed25519", "dutkit", "dutkitd"];
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) fn absolute(path: &Path) -> Result<PathBuf, ReleaseError> {
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|_| ReleaseError::UnsafeInput)?
            .join(path)
    };
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(ReleaseError::UnsafeInput);
    }
    Ok(path.components().collect())
}

pub(super) fn directory(path: &Path) -> Result<OwnedFd, ReleaseError> {
    let mut fd = open("/", DIR_FLAGS, Mode::empty()).map_err(|_| ReleaseError::UnsafeInput)?;
    for component in path.components() {
        if let Component::Normal(name) = component {
            fd = openat(&fd, name, DIR_FLAGS, Mode::empty())
                .map_err(|_| ReleaseError::UnsafeInput)?;
        }
        let stat = fstat(&fd).map_err(|_| ReleaseError::UnsafeInput)?;
        if (stat.st_uid != geteuid().as_raw() && stat.st_uid != 0)
            || (stat.st_mode & 0o022 != 0 && !(stat.st_uid == 0 && stat.st_mode & 0o1000 != 0))
        {
            return Err(ReleaseError::UnsafeInput);
        }
    }
    Ok(fd)
}

pub(super) fn same(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
        && a.st_mode == b.st_mode
        && a.st_uid == b.st_uid
        && a.st_gid == b.st_gid
        && a.st_nlink == b.st_nlink
        && a.st_size == b.st_size
        && a.st_mtime == b.st_mtime
        && a.st_mtime_nsec == b.st_mtime_nsec
        && a.st_ctime == b.st_ctime
        && a.st_ctime_nsec == b.st_ctime_nsec
}

struct Leaf {
    file: File,
    stamp: Stat,
}
impl Leaf {
    fn open(
        parent: &OwnedFd,
        name: &std::ffi::OsStr,
        binary: bool,
        max: u64,
    ) -> Result<Self, ReleaseError> {
        let pinned = openat(
            parent,
            name,
            OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| ReleaseError::UnsafeInput)?;
        let stamp = fstat(&pinned).map_err(|_| ReleaseError::UnsafeInput)?;
        let mode = stamp.st_mode & 0o7777;
        if FileType::from_raw_mode(stamp.st_mode) != FileType::RegularFile
            || stamp.st_uid != geteuid().as_raw()
            || stamp.st_nlink != 1
            || !(mode == 0o600 || binary && mode == 0o700)
            || stamp.st_size < 0
            || stamp.st_size as u64 > max
        {
            return Err(ReleaseError::UnsafeInput);
        }
        let fd = open(
            format!("/proc/self/fd/{}", pinned.as_raw_fd()),
            OFlags::RDONLY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| ReleaseError::UnsafeInput)?;
        if !same(&stamp, &fstat(&fd).map_err(|_| ReleaseError::UnsafeInput)?) {
            return Err(ReleaseError::InputChanged);
        }
        Ok(Self {
            file: File::from(fd),
            stamp,
        })
    }
    fn check(&self, parent: &OwnedFd, name: &std::ffi::OsStr) -> Result<(), ReleaseError> {
        let now = fstat(&self.file).map_err(|_| ReleaseError::InputChanged)?;
        let path = statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| ReleaseError::InputChanged)?;
        if !same(&self.stamp, &now) || !same(&self.stamp, &path) {
            return Err(ReleaseError::InputChanged);
        }
        Ok(())
    }
    fn read_small(&mut self, max: u64) -> Result<Vec<u8>, ReleaseError> {
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(max + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ReleaseError::UnsafeInput)?;
        if bytes.len() as u64 > max
            || bytes.len() as u64 != self.stamp.st_size as u64
            || !same(
                &self.stamp,
                &fstat(&self.file).map_err(|_| ReleaseError::InputChanged)?,
            )
        {
            return Err(ReleaseError::InputChanged);
        }
        Ok(bytes)
    }
}

pub(super) struct Inputs {
    root_path: PathBuf,
    root: OwnedFd,
    root_stamp: Stat,
    leaves: Vec<Leaf>,
    key_path: PathBuf,
    key_parent: OwnedFd,
    key: Leaf,
}

impl Inputs {
    pub(super) fn require_executable_pair(&self) -> Result<(), ReleaseError> {
        if self.leaves[2..]
            .iter()
            .any(|leaf| leaf.stamp.st_mode & 0o7777 != 0o700)
        {
            return Err(ReleaseError::UnsafeInput);
        }
        Ok(())
    }

    pub(super) fn daemon_exec_path(&self) -> Result<PathBuf, ReleaseError> {
        self.finish()?;
        // The child's exec resolves this retained regular inode before
        // CLOEXEC closes the descriptor. Only ELF artifacts are accepted.
        Ok(PathBuf::from(format!(
            "/proc/self/fd/{}",
            self.leaves[3].file.as_raw_fd()
        )))
    }

    pub(super) fn copy_bundle(&mut self, destination: &OwnedFd) -> Result<(), ReleaseError> {
        self.finish()?;
        for (index, (name, leaf)) in NAMES.into_iter().zip(&mut self.leaves).enumerate() {
            let mode = Mode::from_bits_truncate(if index < 2 { 0o600 } else { 0o700 });
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let fd =
                openat(destination, name, flags, mode).map_err(|_| ReleaseError::UnsafeInput)?;
            rustix::fs::fchmod(&fd, mode).map_err(|_| ReleaseError::UnsafeInput)?;
            let mut output = File::from(fd);
            leaf.file
                .seek(SeekFrom::Start(0))
                .map_err(|_| ReleaseError::InputChanged)?;
            let size = leaf.stamp.st_size as u64;
            let copied = std::io::copy(&mut (&mut leaf.file).take(size + 1), &mut output)
                .map_err(|_| ReleaseError::UnsafeInput)?;
            if copied != size {
                return Err(ReleaseError::InputChanged);
            }
            output.sync_all().map_err(|_| ReleaseError::UnsafeInput)?;
        }
        rustix::fs::fsync(destination).map_err(|_| ReleaseError::UnsafeInput)?;
        self.finish()
    }

    pub fn open(root: &Path, key: &Path) -> Result<Self, ReleaseError> {
        let root_path = absolute(root)?;
        let key_path = absolute(key)?;
        if key_path.starts_with(&root_path) {
            return Err(ReleaseError::InvalidTrust);
        }
        let root = directory(&root_path)?;
        let root_stamp = fstat(&root).map_err(|_| ReleaseError::UnsafeInput)?;
        if root_stamp.st_uid != geteuid().as_raw() || root_stamp.st_mode & 0o7777 != 0o700 {
            return Err(ReleaseError::UnsafeInput);
        }
        enumerate(&root)?;
        let mut leaves = Vec::with_capacity(4);
        for (index, name) in NAMES.iter().enumerate() {
            leaves.push(Leaf::open(
                &root,
                name.as_ref(),
                index >= 2,
                match index {
                    0 => 16384,
                    1 => 64,
                    _ => MAX_BINARY,
                },
            )?);
        }
        if leaves[1].stamp.st_size != 64 {
            return Err(ReleaseError::InvalidSignature);
        }
        let key_parent = directory(key_path.parent().ok_or(ReleaseError::InvalidTrust)?)?;
        let key = Leaf::open(
            &key_parent,
            key_path.file_name().ok_or(ReleaseError::InvalidTrust)?,
            false,
            4096,
        )?;
        Ok(Self {
            root_path,
            root,
            root_stamp,
            leaves,
            key_path,
            key_parent,
            key,
        })
    }
    pub fn check_key(&mut self, bytes: &[u8]) -> Result<(), ReleaseError> {
        if self.key.read_small(4096)? != bytes {
            return Err(ReleaseError::InputChanged);
        }
        self.finish()
    }
    pub fn small_file(&mut self, name: &str, max: u64) -> Result<Vec<u8>, ReleaseError> {
        let index = NAMES
            .iter()
            .position(|n| *n == name)
            .ok_or(ReleaseError::UnsafeInput)?;
        self.leaves[index].read_small(max)
    }
    pub fn verify_artifact(
        &mut self,
        artifact: &ReleaseArtifact,
        arch: &str,
    ) -> Result<(), ReleaseError> {
        let index = NAMES
            .iter()
            .position(|n| *n == artifact.name)
            .ok_or(ReleaseError::InvalidArtifact)?;
        let leaf = &mut self.leaves[index];
        if leaf.stamp.st_size as u64 != artifact.size_bytes {
            return Err(ReleaseError::InvalidArtifact);
        }
        let mut hash = Sha256::new();
        let mut buffer = [0u8; 32 * 1024];
        let mut header = [0u8; 64];
        let mut total = 0u64;
        loop {
            let remaining = artifact.size_bytes.saturating_sub(total);
            let limit = buffer.len().min(remaining as usize + 1);
            let count = leaf
                .file
                .read(&mut buffer[..limit])
                .map_err(|_| ReleaseError::InvalidArtifact)?;
            if count == 0 {
                break;
            }
            let header_start = total.min(64) as usize;
            let header_count = count.min(64 - header_start);
            header[header_start..header_start + header_count]
                .copy_from_slice(&buffer[..header_count]);
            total += count as u64;
            if total > artifact.size_bytes {
                return Err(ReleaseError::InvalidArtifact);
            }
            hash.update(&buffer[..count]);
        }
        if total != artifact.size_bytes
            || super::hex(&hash.finalize()) != artifact.sha256
            || !valid_elf(&header, arch)
            || !same(
                &leaf.stamp,
                &fstat(&leaf.file).map_err(|_| ReleaseError::InputChanged)?,
            )
        {
            return Err(ReleaseError::InvalidArtifact);
        }
        Ok(())
    }
    pub fn finish(&self) -> Result<(), ReleaseError> {
        enumerate(&self.root)?;
        if !same(
            &self.root_stamp,
            &fstat(&self.root).map_err(|_| ReleaseError::InputChanged)?,
        ) || !same(
            &self.root_stamp,
            &fstat(directory(&self.root_path)?).map_err(|_| ReleaseError::InputChanged)?,
        ) {
            return Err(ReleaseError::InputChanged);
        }
        for (leaf, name) in self.leaves.iter().zip(NAMES) {
            leaf.check(&self.root, name.as_ref())?;
        }
        let name = self
            .key_path
            .file_name()
            .ok_or(ReleaseError::InputChanged)?;
        self.key.check(&self.key_parent, name)?;
        self.key.check(
            &directory(self.key_path.parent().ok_or(ReleaseError::InputChanged)?)?,
            name,
        )
    }
}

fn enumerate(root: &OwnedFd) -> Result<(), ReleaseError> {
    let mut count = 0;
    let entries = Dir::read_from(root).map_err(|_| ReleaseError::UnsafeInput)?;
    for entry in entries {
        let entry = entry.map_err(|_| ReleaseError::UnsafeInput)?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        count += 1;
        if count > 4 || !NAMES.iter().any(|expected| expected.as_bytes() == name) {
            return Err(ReleaseError::UnsafeInput);
        }
    }
    if count != 4 {
        return Err(ReleaseError::UnsafeInput);
    }
    Ok(())
}

fn valid_elf(header: &[u8; 64], arch: &str) -> bool {
    &header[..4] == b"\x7fELF"
        && header[4] == 2
        && header[5] == 1
        && header[6] == 1
        && matches!(u16::from_le_bytes([header[16], header[17]]), 2 | 3)
        && u16::from_le_bytes([header[18], header[19]]) == if arch == "x86_64" { 62 } else { 183 }
        && u32::from_le_bytes(header[20..24].try_into().expect("fixed header range")) == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("bundle");
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        for name in NAMES {
            fs::write(root.join(name), [0; 64]).unwrap();
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o600)).unwrap();
        }
        let key = temp.path().join("key");
        fs::write(&key, b"key").unwrap();
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
        (temp, root, key)
    }

    #[test]
    fn retained_descriptors_reject_deterministic_between_stage_changes() {
        for change in 0..10 {
            let (temp, root, key) = fixture();
            let mut input = Inputs::open(&root, &key).unwrap();
            input.check_key(b"key").unwrap();
            input.small_file("manifest.toml", 16384).unwrap();
            match change {
                0 => fs::write(root.join("dutkit"), [1; 64]).unwrap(),
                1 => {
                    fs::rename(root.join("dutkit"), temp.path().join("old")).unwrap();
                    fs::write(root.join("dutkit"), [0; 64]).unwrap();
                    fs::set_permissions(root.join("dutkit"), fs::Permissions::from_mode(0o600))
                        .unwrap();
                }
                2 => fs::set_permissions(root.join("dutkit"), fs::Permissions::from_mode(0o700))
                    .unwrap(),
                3 => fs::write(root.join("manifest.toml"), [1; 64]).unwrap(),
                4 => fs::write(root.join("extra"), b"extra").unwrap(),
                5 => {
                    fs::rename(&root, temp.path().join("old-root")).unwrap();
                    fs::create_dir(&root).unwrap();
                    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
                }
                6 => fs::write(&key, b"new").unwrap(),
                7 => {
                    fs::rename(&key, temp.path().join("old-key")).unwrap();
                    fs::write(&key, b"key").unwrap();
                    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
                }
                8 => fs::hard_link(root.join("dutkit"), temp.path().join("alias")).unwrap(),
                _ => fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o777)).unwrap(),
            }
            assert!(input.finish().is_err(), "accepted change {change}");
        }
    }

    #[test]
    fn pre_read_stamps_reject_changed_bytes_even_at_the_same_length() {
        let (_temp, root, key) = fixture();
        let mut input = Inputs::open(&root, &key).unwrap();
        fs::write(root.join("manifest.toml"), [1; 64]).unwrap();
        assert!(input.small_file("manifest.toml", 16384).is_err());
    }
}
