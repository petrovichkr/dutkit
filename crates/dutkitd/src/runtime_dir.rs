//! Linux-only private runtime-directory anchor. Requires a mounted `/proc` with
//! `/proc/self/fd` available. No database is opened and no permissions repaired.
//!
//! Hold the guard for the entire database lifetime. Trusted directory ownership
//! assumes other processes running as the same effective UID are trusted, too.

use std::{
    fmt,
    os::fd::{AsRawFd, OwnedFd},
    path::{Component, Path, PathBuf},
};

use rustix::{
    fs::{Mode, OFlags, fstat, open, openat},
    process::geteuid,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuntimeDirError {
    NonCanonical,
    Inaccessible,
    WrongOwner,
    WrongMode,
    ProcUnavailable,
}

impl fmt::Display for RuntimeDirError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NonCanonical => "runtime directory requires an absolute canonical path",
            Self::Inaccessible => "runtime directory cannot be opened without symlinks",
            Self::WrongOwner => "runtime directory must belong to the effective user",
            Self::WrongMode => "runtime directory must have mode 0700",
            Self::ProcUnavailable => "runtime directory requires /proc/self/fd",
        })
    }
}

impl std::error::Error for RuntimeDirError {}

pub struct RuntimeDir {
    directory: OwnedFd,
}

impl fmt::Debug for RuntimeDir {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RuntimeDir").finish_non_exhaustive()
    }
}

fn validate_owner_mode(owner: u32, mode: u32, effective_uid: u32) -> Result<(), RuntimeDirError> {
    if owner != effective_uid {
        return Err(RuntimeDirError::WrongOwner);
    }
    if mode & 0o7777 != 0o700 {
        return Err(RuntimeDirError::WrongMode);
    }
    Ok(())
}

impl RuntimeDir {
    /// Opens an existing private directory, refusing symlinks in every component.
    /// Does not create directories, chmod existing paths, or touch foreign files.
    pub fn open_existing(path: &Path) -> Result<Self, RuntimeDirError> {
        let normalized: PathBuf = path.components().collect();
        if normalized.as_os_str() != path.as_os_str()
            || !path.is_absolute()
            || path
                .components()
                .any(|c| !matches!(c, Component::RootDir | Component::Normal(_)))
        {
            return Err(RuntimeDirError::NonCanonical);
        }
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut directory =
            open("/", flags, Mode::empty()).map_err(|_| RuntimeDirError::Inaccessible)?;
        for component in path.components() {
            if let Component::Normal(name) = component {
                directory = openat(&directory, name, flags, Mode::empty())
                    .map_err(|_| RuntimeDirError::Inaccessible)?;
            }
            let ancestor = fstat(&directory).map_err(|_| RuntimeDirError::Inaccessible)?;
            let euid = geteuid().as_raw();
            let trusted_owner = ancestor.st_uid == 0 || ancestor.st_uid == euid;
            let safe_writes = ancestor.st_mode & 0o022 == 0
                || (ancestor.st_uid == 0 && ancestor.st_mode & 0o1000 != 0);
            if !trusted_owner || !safe_writes {
                return Err(RuntimeDirError::Inaccessible);
            }
        }
        let stat = fstat(&directory).map_err(|_| RuntimeDirError::Inaccessible)?;
        validate_owner_mode(stat.st_uid, stat.st_mode, geteuid().as_raw())?;
        let proc_path = format!("/proc/self/fd/{}", directory.as_raw_fd());
        let proc_directory = open(
            proc_path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| RuntimeDirError::ProcUnavailable)?;
        let proc_stat = fstat(&proc_directory).map_err(|_| RuntimeDirError::ProcUnavailable)?;
        if proc_stat.st_dev != stat.st_dev || proc_stat.st_ino != stat.st_ino {
            return Err(RuntimeDirError::ProcUnavailable);
        }
        Ok(Self { directory })
    }

    /// Descriptor-anchored SQLite path, valid only while this guard stays alive.
    /// Caller must not accept client-supplied filenames under this directory.
    pub fn database_path(&self) -> PathBuf {
        PathBuf::from(format!(
            "/proc/self/fd/{}/runtime.sqlite",
            self.directory.as_raw_fd()
        ))
    }

    /// Fixed local operator endpoint, never a client-selected child path.
    pub(crate) fn operator_path(&self) -> PathBuf {
        PathBuf::from(format!(
            "/proc/self/fd/{}/operator.sock",
            self.directory.as_raw_fd()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_mismatch_is_simulated_without_changing_users() {
        assert_eq!(
            validate_owner_mode(42, 0o40700, 43),
            Err(RuntimeDirError::WrongOwner)
        );
        assert_eq!(validate_owner_mode(42, 0o40700, 42), Ok(()));
        assert_eq!(
            validate_owner_mode(42, 0o40750, 42),
            Err(RuntimeDirError::WrongMode)
        );
    }
}
