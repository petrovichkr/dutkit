//! Fixed typed Linux process driver. No user-provided executable or argv.
use dutkit_core::os_setup::{
    ActiveState, LocalServiceDriver, OsSetupError, RequiredPackage, ServiceEffect,
    ServiceObservation, UNIT_ROOT, UnitName,
};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use std::{
    collections::BTreeMap,
    io::Read,
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, OsSetupError>;
const LIMIT: usize = 65_536;

pub(super) struct ProcessDriver;
struct Output {
    success: bool,
    code: Option<i32>,
    stdout: Vec<u8>,
}

fn command(program: &str, argv: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(argv)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .env("SYSTEMD_PAGER", "")
        .env("SYSTEMD_COLORS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}
fn nonblocking(fd: &impl std::os::fd::AsFd) -> Result<()> {
    let flags = fcntl_getfl(fd).map_err(|_| OsSetupError::Preconditions)?;
    fcntl_setfl(fd, flags | OFlags::NONBLOCK).map_err(|_| OsSetupError::Preconditions)
}
fn drain(reader: &mut impl Read, bytes: &mut Vec<u8>) -> Result<bool> {
    let mut buffer = [0; 4096];
    // Limit both memory and work, even if a writer never closes the pipe.
    for _ in 0..17 {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                if bytes.len() + count > LIMIT {
                    return Err(OsSetupError::Preconditions);
                }
                bytes.extend_from_slice(&buffer[..count]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(OsSetupError::Preconditions),
        }
    }
    Ok(false)
}
fn capture(mut command: Command, timeout: Duration) -> Result<Output> {
    let mut child = command.spawn().map_err(|_| OsSetupError::Preconditions)?;
    let result = capture_child(&mut child, timeout);
    if result.is_err() {
        // Killing this process is not proof that a systemd operation stopped.
        // The core journal stays pending on every effect failure.
        let _ = child.kill();
        let deadline = Instant::now() + Duration::from_millis(100);
        while Instant::now() < deadline {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
    result
}
fn capture_child(child: &mut Child, timeout: Duration) -> Result<Output> {
    let mut stdout: ChildStdout = child.stdout.take().ok_or(OsSetupError::Preconditions)?;
    let mut stderr: ChildStderr = child.stderr.take().ok_or(OsSetupError::Preconditions)?;
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err(OsSetupError::Preconditions);
        }
        let out_end = drain(&mut stdout, &mut out)?;
        let err_end = drain(&mut stderr, &mut err)?;
        if let Some(status) = child.try_wait().map_err(|_| OsSetupError::Preconditions)? {
            if out_end && err_end {
                return Ok(Output {
                    success: status.success(),
                    code: status.code(),
                    stdout: out,
                });
            }
        }
        thread::sleep(Duration::from_millis(3));
    }
}

const SHOW: &[&str] = &[
    "--no-pager",
    "--no-ask-password",
    "--all",
    "show",
    "--property=Id,Names,LoadState,FragmentPath,DropInPaths,UnitFileState,ActiveState,SubState,MainPID,UID,Transient,NeedDaemonReload",
    "--",
];
fn parse_observation(bytes: &[u8], unit: &str) -> Result<ServiceObservation> {
    let text = std::str::from_utf8(bytes).map_err(|_| OsSetupError::Preconditions)?;
    let mut properties = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or(OsSetupError::Preconditions)?;
        if properties.insert(key, value).is_some() {
            return Err(OsSetupError::Preconditions);
        }
    }
    let get = |key| {
        properties
            .get(key)
            .copied()
            .ok_or(OsSetupError::Preconditions)
    };
    if properties.len() != 12
        || get("Id")? != unit
        || get("Names")? != unit
        || !get("DropInPaths")?.is_empty()
        || get("Transient")? != "no"
        || get("NeedDaemonReload")? != "no"
    {
        return Err(OsSetupError::Conflict);
    }
    if get("LoadState")? == "not-found" {
        if get("FragmentPath")?.is_empty()
            && get("UnitFileState")?.is_empty()
            && get("ActiveState")? == "inactive"
            && get("SubState")? == "dead"
            && get("MainPID")? == "0"
        {
            return Ok(ServiceObservation::Missing);
        }
        return Err(OsSetupError::Conflict);
    }
    if get("LoadState")? != "loaded"
        || get("FragmentPath")? != format!("{UNIT_ROOT}/{unit}")
        || get("UnitFileState")? != "disabled"
    {
        return Err(OsSetupError::Conflict);
    }
    match (get("ActiveState")?, get("SubState")?, get("MainPID")?) {
        ("inactive", "dead", "0") => Ok(ServiceObservation::Loaded {
            active: ActiveState::Inactive,
            main_uid: None,
        }),
        ("active", "running", pid) if pid.parse::<u32>().is_ok_and(|pid| pid != 0) => {
            let uid = get("UID")?
                .parse::<u32>()
                .map_err(|_| OsSetupError::Preconditions)?;
            if uid == 0 || uid == u32::MAX {
                return Err(OsSetupError::Preconditions);
            }
            Ok(ServiceObservation::Loaded {
                active: ActiveState::Active,
                main_uid: Some(uid),
            })
        }
        _ => Err(OsSetupError::Conflict),
    }
}

impl LocalServiceDriver for ProcessDriver {
    fn systemd_available(&mut self) -> Result<()> {
        let output = capture(
            command("/usr/bin/systemctl", &["--version"]),
            Duration::from_secs(2),
        )?;
        if !output.success || !output.stdout.starts_with(b"systemd 257 ") {
            return Err(OsSetupError::Preconditions);
        }
        Ok(())
    }
    fn package_installed(&mut self, package: RequiredPackage) -> Result<()> {
        let output = capture(
            command(
                "/usr/bin/dpkg-query",
                &["-W", "-f=${db:Status-Status}\\n", package.as_str()],
            ),
            Duration::from_secs(2),
        )?;
        if !output.success || output.stdout != b"installed\n" {
            return Err(OsSetupError::Preconditions);
        }
        Ok(())
    }
    fn observe(&mut self, unit: &UnitName) -> Result<ServiceObservation> {
        let mut argv = SHOW.to_vec();
        argv.push(unit.as_str());
        let output = capture(command("/usr/bin/systemctl", &argv), Duration::from_secs(2))?;
        let observation = parse_observation(&output.stdout, unit.as_str())?;
        if !(output.success || output.code == Some(4) && observation == ServiceObservation::Missing)
        {
            return Err(OsSetupError::Preconditions);
        }
        Ok(observation)
    }
    fn effect(&mut self, effect: ServiceEffect, unit: &UnitName) -> Result<()> {
        let mut argv = vec!["--no-pager", "--no-ask-password"];
        match effect {
            ServiceEffect::DaemonReload => argv.push("daemon-reload"),
            ServiceEffect::Start => {
                argv.extend(["start", "--", unit.as_str()]);
            }
        }
        let output = capture(command("/usr/bin/systemctl", &argv), Duration::from_secs(5))
            .map_err(|_| OsSetupError::NeedsRecovery)?;
        if !output.success {
            return Err(OsSetupError::NeedsRecovery);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const UNIT: &str = "dutkit-lab-machine.service";
    fn loaded() -> String {
        format!(
            "Id={UNIT}\nNames={UNIT}\nLoadState=loaded\nFragmentPath={UNIT_ROOT}/{UNIT}\nDropInPaths=\nUnitFileState=disabled\nActiveState=inactive\nSubState=dead\nMainPID=0\nUID=[not set]\nTransient=no\nNeedDaemonReload=no\n"
        )
    }
    #[test]
    fn strict_manager_observation_rejects_masks_aliases_dropins_enabled_and_unknown() {
        assert_eq!(
            parse_observation(loaded().as_bytes(), UNIT).unwrap(),
            ServiceObservation::Loaded {
                active: ActiveState::Inactive,
                main_uid: None
            }
        );
        for (old, new) in [
            ("LoadState=loaded", "LoadState=masked"),
            ("DropInPaths=", "DropInPaths=/etc/foreign.conf"),
            ("UnitFileState=disabled", "UnitFileState=enabled"),
            ("UnitFileState=disabled", "UnitFileState=linked"),
            ("NeedDaemonReload=no", "NeedDaemonReload=yes"),
            ("Transient=no", "Transient=yes"),
            ("SubState=dead", "SubState=failed"),
            (
                "Names=dutkit-lab-machine.service",
                "Names=dutkit-lab-machine.service foreign.service",
            ),
            ("/etc/systemd/system/", "/run/systemd/system/"),
        ] {
            assert!(
                parse_observation(loaded().replace(old, new).as_bytes(), UNIT).is_err(),
                "{old}"
            );
        }
        let active = loaded()
            .replace("ActiveState=inactive", "ActiveState=active")
            .replace("SubState=dead", "SubState=running")
            .replace("MainPID=0", "MainPID=42")
            .replace("UID=[not set]", "UID=1000");
        assert_eq!(
            parse_observation(active.as_bytes(), UNIT).unwrap(),
            ServiceObservation::Loaded {
                active: ActiveState::Active,
                main_uid: Some(1000)
            }
        );
        assert!(parse_observation(active.replace("UID=1000", "UID=0").as_bytes(), UNIT).is_err());
        assert!(parse_observation(format!("{}DropInPaths=\n", loaded()).as_bytes(), UNIT).is_err());
        let missing = loaded()
            .replace("LoadState=loaded", "LoadState=not-found")
            .replace(&format!("FragmentPath={UNIT_ROOT}/{UNIT}"), "FragmentPath=")
            .replace("UnitFileState=disabled", "UnitFileState=");
        assert_eq!(
            parse_observation(missing.as_bytes(), UNIT).unwrap(),
            ServiceObservation::Missing
        );
    }
    #[test]
    fn owned_child_timeout_overflow_and_failure_are_bounded_and_redacted() {
        let start = Instant::now();
        assert!(
            capture(
                command("/bin/sh", &["-c", "sleep 1"]),
                Duration::from_millis(15)
            )
            .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(
            capture(
                command("/bin/sh", &["-c", "head -c 65537 /dev/zero"]),
                Duration::from_secs(1)
            )
            .is_err()
        );
        let output = capture(
            command("/bin/sh", &["-c", "printf secret >&2; exit 1"]),
            Duration::from_secs(1),
        )
        .unwrap();
        assert!(!output.success);
        assert!(output.stdout.is_empty());
    }
}
