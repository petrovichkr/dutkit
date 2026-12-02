//! Shared read-only Linux credential/policy input. No arbitrary device paths, writes,
//! chmod, symlink traversal, secret diagnostics or implicit privilege escalation.
use std::{fmt, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrivateFileError;

impl fmt::Display for PrivateFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("protected configuration unavailable or unsafe")
    }
}
impl std::error::Error for PrivateFileError {}

pub fn read_private_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, PrivateFileError> {
    #[cfg(target_os = "linux")]
    {
        read_linux(path, max_bytes)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, max_bytes);
        Err(PrivateFileError)
    }
}

#[cfg(target_os = "linux")]
fn read_linux(path: &Path, max_bytes: usize) -> Result<Vec<u8>, PrivateFileError> {
    use rustix::{
        fs::{AtFlags, FileType, Mode, OFlags, fstat, open, openat, statat},
        process::geteuid,
    };
    use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Component};
    if max_bytes == 0 || max_bytes > 1_048_576 {
        return Err(PrivateFileError);
    }
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|_| PrivateFileError)?
            .join(path)
    };
    if absolute
        .components()
        .any(|part| matches!(part, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(PrivateFileError);
    }
    let name = absolute.file_name().ok_or(PrivateFileError)?;
    let parent = absolute.parent().ok_or(PrivateFileError)?;
    let euid = geteuid().as_raw();
    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut directory = open("/", directory_flags, Mode::empty()).map_err(|_| PrivateFileError)?;
    for part in parent.components() {
        if let Component::Normal(name) = part {
            directory = openat(&directory, name, directory_flags, Mode::empty())
                .map_err(|_| PrivateFileError)?;
        }
        let stat = fstat(&directory).map_err(|_| PrivateFileError)?;
        // A root-owned sticky directory (/tmp) is acceptable. Other ancestors
        // must not be writable by a different principal or group.
        let trusted_owner = stat.st_uid == euid || stat.st_uid == 0;
        let safe_writes =
            stat.st_mode & 0o022 == 0 || (stat.st_uid == 0 && stat.st_mode & 0o1000 != 0);
        if !trusted_owner || !safe_writes {
            return Err(PrivateFileError);
        }
    }
    let before =
        statat(&directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| PrivateFileError)?;
    if FileType::from_raw_mode(before.st_mode) != FileType::RegularFile
        || before.st_uid != euid
        || before.st_mode & 0o7777 != 0o600
        || before.st_nlink != 1
        || before.st_size < 0
        || before.st_size as u64 > max_bytes as u64
    {
        return Err(PrivateFileError);
    }
    let fd = openat(
        &directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| PrivateFileError)?;
    let opened = fstat(&fd).map_err(|_| PrivateFileError)?;
    if opened.st_dev != before.st_dev
        || opened.st_ino != before.st_ino
        || opened.st_mode != before.st_mode
        || opened.st_uid != before.st_uid
        || opened.st_nlink != 1
        || opened.st_size != before.st_size
    {
        return Err(PrivateFileError);
    }
    let mut file = File::from(fd);
    let first = file.metadata().map_err(|_| PrivateFileError)?;
    let mut bytes = Vec::new();
    (&mut file)
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| PrivateFileError)?;
    let last = file.metadata().map_err(|_| PrivateFileError)?;
    if bytes.len() > max_bytes
        || bytes.len() as u64 != last.len()
        || first.len() != last.len()
        || first.mtime() != last.mtime()
        || first.mtime_nsec() != last.mtime_nsec()
        || first.ctime() != last.ctime()
        || first.ctime_nsec() != last.ctime_nsec()
        || first.mode() != last.mode()
        || last.uid() != euid
        || last.nlink() != 1
    {
        return Err(PrivateFileError);
    }
    Ok(bytes)
}
