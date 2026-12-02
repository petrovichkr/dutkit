//! Local trusted administration, entirely separate from the gateway runtime.
use clap::{Subcommand, ValueEnum};
use dutkit_protocol::Id;
use dutkitd::auth_file::{BearerRole, CredentialFile, MAX_CREDENTIAL_FILE_BYTES};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, FileType, FlockOperation, Mode, OFlags, RenameFlags, Stat},
    process::geteuid,
};
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::ExitCode,
};

#[derive(Subcommand)]
pub enum Command {
    Init {
        #[arg(long)]
        store: PathBuf,
    },
    Issue {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        credential_id: String,
        #[arg(long)]
        principal: String,
        #[arg(long, value_enum)]
        role: Role,
        #[arg(long)]
        token_file: PathBuf,
    },
    Revoke {
        #[arg(long)]
        store: PathBuf,
        #[arg(long)]
        credential_id: String,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Role {
    Observer,
    Tester,
}

#[derive(Clone, Copy, Debug)]
enum Error {
    Unsafe,
    Invalid,
    Partial,
    Published,
}
type Result<T> = std::result::Result<T, Error>;

pub fn run(command: Command) -> ExitCode {
    match apply(command) {
        Ok(event) => {
            println!("{}", serde_json::json!({"event":event}));
            ExitCode::SUCCESS
        }
        Err(error) => {
            let message = match error {
                Error::Unsafe => "credential administration unavailable or unsafe",
                Error::Invalid => "invalid credential operation or store",
                Error::Partial => "credential store unchanged; unregistered token file may remain",
                Error::Published => {
                    "credential store published; durability unconfirmed; do not retry issuance"
                }
            };
            eprintln!("{}", serde_json::json!({"event":"error","message":message}));
            ExitCode::FAILURE
        }
    }
}

fn apply(command: Command) -> Result<&'static str> {
    let path = match &command {
        Command::Init { store } | Command::Issue { store, .. } | Command::Revoke { store, .. } => {
            store
        }
    };
    let target = Target::open(path)?;
    // Persistent sidecar: never unlink a lock, or another process may lock a
    // different inode. Only cooperative local admin processes share this lock.
    let mut lock_name = target.name.clone();
    lock_name.push(".lock");
    let lock = target.open_lock(&lock_name)?;
    fs::flock(&lock, FlockOperation::LockExclusive).map_err(|_| Error::Unsafe)?;
    target.check_name(&lock_name, &fs::fstat(&lock).map_err(|_| Error::Unsafe)?)?;
    match command {
        Command::Init { .. } => {
            match fs::statat(&target.directory, &target.name, AtFlags::SYMLINK_NOFOLLOW) {
                Err(rustix::io::Errno::NOENT) => {}
                _ => return Err(Error::Unsafe),
            }
            target.publish(
                &CredentialFile::default()
                    .to_json()
                    .map_err(|_| Error::Invalid)?,
                None,
            )?;
            Ok("credentials_initialized")
        }
        Command::Issue {
            credential_id,
            principal,
            role,
            token_file,
            ..
        } => {
            let (mut store, before) = target.read()?;
            let token = store
                .issue(
                    id(credential_id)?,
                    id(principal)?,
                    match role {
                        Role::Observer => BearerRole::Observer,
                        Role::Tester => BearerRole::Tester,
                    },
                )
                .map_err(|_| Error::Invalid)?;
            let bytes = store.to_json().map_err(|_| Error::Invalid)?;
            let output = Target::open(&token_file)?;
            let file = output.create(&output.name)?;
            // From here on failure may leave only our new, unregistered token.
            // Do not unlink it: deletion races can remove a foreign replacement.
            let written = output
                .write(file, token.expose_secret().as_bytes())
                .map_err(|_| Error::Partial)?;
            output
                .check_name(&output.name, &written)
                .map_err(|_| Error::Partial)?;
            target
                .publish(&bytes, Some(&before))
                .map_err(|error| match error {
                    Error::Published => error,
                    _ => Error::Partial,
                })?;
            Ok("credential_issued")
        }
        Command::Revoke { credential_id, .. } => {
            let (mut store, before) = target.read()?;
            if !store
                .revoke(&id(credential_id)?)
                .map_err(|_| Error::Invalid)?
            {
                return Err(Error::Invalid);
            }
            target.publish(&store.to_json().map_err(|_| Error::Invalid)?, Some(&before))?;
            Ok("credential_revoked")
        }
    }
}

fn id(value: String) -> Result<Id> {
    Id::try_from(value).map_err(|_| Error::Invalid)
}

struct Target {
    directory: OwnedFd,
    name: OsString,
}
impl Target {
    fn open(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(Error::Unsafe);
        }
        let name = path.file_name().ok_or(Error::Unsafe)?.to_owned();
        let parent = path.parent().ok_or(Error::Unsafe)?;
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let mut directory = fs::open("/", flags, Mode::empty()).map_err(|_| Error::Unsafe)?;
        for component in parent.components() {
            if let Component::Normal(name) = component {
                directory = fs::openat(&directory, name, flags, Mode::empty())
                    .map_err(|_| Error::Unsafe)?;
            }
            let stat = fs::fstat(&directory).map_err(|_| Error::Unsafe)?;
            if !(stat.st_uid == geteuid().as_raw() || stat.st_uid == 0)
                || !(stat.st_mode & 0o022 == 0 || (stat.st_uid == 0 && stat.st_mode & 0o1000 != 0))
            {
                return Err(Error::Unsafe);
            }
        }
        let stat = fs::fstat(&directory).map_err(|_| Error::Unsafe)?;
        if stat.st_uid != geteuid().as_raw() || stat.st_mode & 0o7777 != 0o700 {
            return Err(Error::Unsafe);
        }
        Ok(Self { directory, name })
    }

    fn create(&self, name: &OsString) -> Result<File> {
        let fd = fs::openat(
            &self.directory,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| Error::Unsafe)?;
        let stat = fs::fstat(&fd).map_err(|_| Error::Unsafe)?;
        private(&stat)?;
        self.check_name(name, &stat)?;
        Ok(File::from(fd))
    }

    fn open_lock(&self, name: &OsString) -> Result<OwnedFd> {
        let fd = fs::openat(
            &self.directory,
            name,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(|_| Error::Unsafe)?;
        let stat = fs::fstat(&fd).map_err(|_| Error::Unsafe)?;
        private(&stat)?;
        if stat.st_size != 0 {
            return Err(Error::Unsafe);
        }
        self.check_name(name, &stat)?;
        Ok(fd)
    }

    fn check_name(&self, name: &OsString, before: &Stat) -> Result<()> {
        let now = fs::statat(&self.directory, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| Error::Unsafe)?;
        private(&now)?;
        if !same(before, &now) {
            return Err(Error::Unsafe);
        }
        Ok(())
    }

    fn read(&self) -> Result<(CredentialFile, Stat)> {
        let before = fs::statat(&self.directory, &self.name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| Error::Unsafe)?;
        private(&before)?;
        let fd = fs::openat(
            &self.directory,
            &self.name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| Error::Unsafe)?;
        self.check_name(&self.name, &fs::fstat(&fd).map_err(|_| Error::Unsafe)?)?;
        let mut file = File::from(fd);
        let mut bytes = Vec::new();
        (&mut file)
            .take(MAX_CREDENTIAL_FILE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Unsafe)?;
        let after = fs::fstat(&file).map_err(|_| Error::Unsafe)?;
        if !same(&before, &after) || after.st_size as usize != bytes.len() {
            return Err(Error::Unsafe);
        }
        self.check_name(&self.name, &after)?;
        Ok((
            CredentialFile::parse(&bytes).map_err(|_| Error::Invalid)?,
            after,
        ))
    }

    fn write(&self, mut file: File, bytes: &[u8]) -> Result<Stat> {
        file.write_all(bytes).map_err(|_| Error::Unsafe)?;
        file.sync_all().map_err(|_| Error::Unsafe)?;
        fs::fsync(&self.directory).map_err(|_| Error::Unsafe)?;
        let written = fs::fstat(&file).map_err(|_| Error::Unsafe)?;
        private(&written)?;
        if written.st_size as usize != bytes.len() {
            return Err(Error::Unsafe);
        }
        Ok(written)
    }

    fn publish(&self, bytes: &[u8], before: Option<&Stat>) -> Result<()> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|_| Error::Unsafe)?;
        let name = OsString::from(format!(".dutkit-{:032x}.tmp", u128::from_ne_bytes(random)));
        let file = self.create(&name)?;
        let temp = fs::fstat(&file).map_err(|_| Error::Unsafe)?;
        let written = self.write(file, bytes)?;
        // Check the completed temporary inode and the old target immediately
        // before publication. The 0700 parent excludes other Unix principals.
        let completed = fs::statat(&self.directory, &name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|_| Error::Unsafe)?;
        private(&completed)?;
        if completed.st_ino != temp.st_ino
            || completed.st_dev != temp.st_dev
            || !same(&written, &completed)
        {
            return Err(Error::Unsafe);
        }
        if let Some(before) = before {
            self.check_name(&self.name, before)?;
        }
        fs::renameat_with(
            &self.directory,
            &name,
            &self.directory,
            &self.name,
            if before.is_none() {
                RenameFlags::NOREPLACE
            } else {
                RenameFlags::empty()
            },
        )
        .map_err(|_| Error::Unsafe)?;
        fs::fsync(&self.directory).map_err(|_| Error::Published)
    }
}

fn private(stat: &Stat) -> Result<()> {
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_uid != geteuid().as_raw()
        || stat.st_mode & 0o7777 != 0o600
        || stat.st_nlink != 1
        || stat.st_size < 0
        || stat.st_size as u64 > MAX_CREDENTIAL_FILE_BYTES as u64
    {
        return Err(Error::Unsafe);
    }
    Ok(())
}

fn same(a: &Stat, b: &Stat) -> bool {
    a.st_dev == b.st_dev
        && a.st_ino == b.st_ino
        && a.st_mode == b.st_mode
        && a.st_uid == b.st_uid
        && a.st_nlink == b.st_nlink
        && a.st_size == b.st_size
        && a.st_mtime == b.st_mtime
        && a.st_mtime_nsec == b.st_mtime_nsec
        && a.st_ctime == b.st_ctime
        && a.st_ctime_nsec == b.st_ctime_nsec
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn stale_target_publication_preserves_foreign_bytes_and_leaves_token_inert() {
        for change in ["contents", "inode", "hardlink", "mode"] {
            let directory = tempfile::tempdir().unwrap();
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
            let store_path = directory.path().join("store");
            apply(Command::Init {
                store: store_path.clone(),
            })
            .unwrap();
            let target = Target::open(&store_path).unwrap();
            let (mut store, before) = target.read().unwrap();
            let bearer = store
                .issue(
                    id("one".into()).unwrap(),
                    id("alice".into()).unwrap(),
                    BearerRole::Observer,
                )
                .unwrap();
            let token_path = directory.path().join("token");
            let output = Target::open(&token_path).unwrap();
            output
                .write(
                    output.create(&output.name).unwrap(),
                    bearer.expose_secret().as_bytes(),
                )
                .unwrap();
            let original = std::fs::read(&store_path).unwrap();
            match change {
                "contents" => {
                    let mut modified = original.clone();
                    modified.push(b' ');
                    std::fs::write(&store_path, modified).unwrap();
                }
                "inode" => {
                    let replacement = directory.path().join("replacement");
                    std::fs::write(&replacement, &original).unwrap();
                    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o600))
                        .unwrap();
                    std::fs::rename(replacement, &store_path).unwrap();
                }
                "hardlink" => {
                    std::fs::hard_link(&store_path, directory.path().join("foreign")).unwrap()
                }
                "mode" => {
                    std::fs::set_permissions(&store_path, std::fs::Permissions::from_mode(0o400))
                        .unwrap()
                }
                _ => unreachable!(),
            }
            let foreign = std::fs::read(&store_path).unwrap();
            assert!(matches!(
                target.publish(&store.to_json().unwrap(), Some(&before)),
                Err(Error::Unsafe)
            ));
            assert_eq!(std::fs::read(&store_path).unwrap(), foreign);
            assert!(std::fs::read_to_string(&token_path).unwrap() == bearer.expose_secret());
            // Return only our test mutations to safe reader conditions; no
            // publication occurred, so the newly generated digest is absent.
            if change == "hardlink" {
                std::fs::remove_file(directory.path().join("foreign")).unwrap();
            }
            if change == "mode" {
                std::fs::set_permissions(&store_path, std::fs::Permissions::from_mode(0o600))
                    .unwrap();
            }
            let provider = dutkitd::auth_file::FileCredentialProvider::load(&store_path).unwrap();
            assert!(provider.resolver().resolve(bearer.expose_secret()).is_err());
        }
    }
}
