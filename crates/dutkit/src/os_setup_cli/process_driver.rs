//! Fixed typed Linux process driver. No user-provided executable or argv.
use dutkit_core::os_setup::{
    ActiveState, LocalServiceDriver, OsSetupError, RemovalService, RequiredPackage, ServiceEffect,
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
    classify_observation(properties(bytes)?, unit)
}

fn properties(bytes: &[u8]) -> Result<BTreeMap<&str, &str>> {
    let text = std::str::from_utf8(bytes).map_err(|_| OsSetupError::Preconditions)?;
    let mut properties = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or(OsSetupError::Preconditions)?;
        if properties.insert(key, value).is_some() {
            return Err(OsSetupError::Preconditions);
        }
    }
    Ok(properties)
}

fn classify_observation(
    properties: BTreeMap<&str, &str>,
    unit: &str,
) -> Result<ServiceObservation> {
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

fn cgroup_empty(unit: &UnitName) -> Result<bool> {
    use rustix::fs::{self, Mode};
    use std::fs::File;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let parent = fs::open("/sys/fs/cgroup/system.slice", flags, Mode::empty())
        .map_err(|_| OsSetupError::Preconditions)?;
    let group = match fs::openat(parent, unit.as_str(), flags, Mode::empty()) {
        Ok(group) => group,
        Err(rustix::io::Errno::NOENT) => return Ok(true),
        Err(_) => return Err(OsSetupError::Preconditions),
    };
    let events = fs::openat(
        group,
        "cgroup.events",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|_| OsSetupError::Preconditions)?;
    let mut text = String::new();
    File::from(events)
        .take(1025)
        .read_to_string(&mut text)
        .map_err(|_| OsSetupError::Preconditions)?;
    if text.len() > 1024 {
        return Err(OsSetupError::Preconditions);
    }
    let mut populated = text
        .lines()
        .filter_map(|line| line.strip_prefix("populated "));
    match (populated.next(), populated.next()) {
        (Some("0"), None) => Ok(true),
        (Some("1"), None) => Ok(false),
        _ => Err(OsSetupError::Preconditions),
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
    fn observe_removal(&mut self, unit: &UnitName) -> Result<RemovalService> {
        let mut argv = SHOW.to_vec();
        argv.insert(
            SHOW.len() - 1,
            "--property=Job,ControlGroup,RequiredBy,BoundBy,ConsistsOf,PropagatesStopTo,UpheldBy",
        );
        argv.push(unit.as_str());
        let output = capture(command("/usr/bin/systemctl", &argv), Duration::from_secs(2))?;
        let mut fields = properties(&output.stdout)?;
        for relation in [
            "RequiredBy",
            "BoundBy",
            "ConsistsOf",
            "PropagatesStopTo",
            "UpheldBy",
        ] {
            if fields.remove(relation) != Some("") {
                return Err(OsSetupError::Conflict);
            }
        }
        if !matches!(fields.remove("Job"), Some("" | "0")) {
            return Err(OsSetupError::Conflict);
        }
        let group = fields
            .remove("ControlGroup")
            .ok_or(OsSetupError::Preconditions)?;
        let expected_group = format!("/system.slice/{}", unit.as_str());
        if !group.is_empty() && group != expected_group {
            return Err(OsSetupError::Conflict);
        }
        let pid = fields
            .get("MainPID")
            .and_then(|value| value.parse::<u32>().ok())
            .ok_or(OsSetupError::Preconditions)?;
        let needs_reload = fields.get("NeedDaemonReload") == Some(&"yes");
        if needs_reload {
            fields.insert("NeedDaemonReload", "no");
        }
        let state = classify_observation(fields, unit.as_str())?;
        if !(output.success || output.code == Some(4) && state == ServiceObservation::Missing) {
            return Err(OsSetupError::Preconditions);
        }
        match state {
            ServiceObservation::Loaded {
                active: ActiveState::Active,
                main_uid: Some(uid),
            } if !needs_reload && group == expected_group => {
                Ok(RemovalService::Active { pid, uid })
            }
            ServiceObservation::Loaded {
                active: ActiveState::Inactive,
                ..
            }
            | ServiceObservation::Missing
                if cgroup_empty(unit)? =>
            {
                if needs_reload {
                    Ok(RemovalService::NeedsReload)
                } else if state == ServiceObservation::Missing {
                    Ok(RemovalService::Missing)
                } else {
                    Ok(RemovalService::Inactive)
                }
            }
            _ => Err(OsSetupError::Conflict),
        }
    }
    fn effect(&mut self, effect: ServiceEffect, unit: &UnitName) -> Result<()> {
        let mut argv = vec!["--no-pager", "--no-ask-password"];
        match effect {
            ServiceEffect::DaemonReload => argv.push("daemon-reload"),
            ServiceEffect::Start => {
                argv.extend(["start", "--", unit.as_str()]);
            }
            ServiceEffect::Stop => {
                argv.extend([
                    "--job-mode=ignore-dependencies",
                    "stop",
                    "--",
                    unit.as_str(),
                ]);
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
