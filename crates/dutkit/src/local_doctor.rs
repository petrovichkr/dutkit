//! Opt-in current-machine probes, never an installer or remote executor.
use super::DoctorCheck;
use dutkit_core::topology::ReviewablePlan;
use std::{future::Future, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::Instant,
};

const PIPE_LIMIT: u64 = 65_536;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(1);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(5);
const ENV: [(&str, &str); 3] = [("PATH", "/usr/bin:/bin"), ("LANG", "C"), ("LC_ALL", "C")];
const PACKAGES: [(&str, &str); 4] = [
    ("openssh-client", "package_openssh_client"),
    ("openssh-server", "package_openssh_server"),
    ("tmux", "package_tmux"),
    ("systemd", "package_systemd"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Probe {
    SshVersion,
    SystemdVersion,
    Package(&'static str),
    Service(String),
}

impl Probe {
    fn argv(&self) -> (&'static str, Vec<&str>) {
        match self {
            Self::SshVersion => ("/usr/bin/ssh", vec!["-V"]),
            Self::SystemdVersion => ("/usr/bin/systemctl", vec!["--version"]),
            Self::Package(package) => (
                "/usr/bin/dpkg-query",
                vec!["-W", "-f=${db:Status-Status}\\n", package],
            ),
            Self::Service(unit) => ("/usr/bin/systemctl", vec!["is-active", "--", unit]),
        }
    }
}

#[derive(Debug)]
struct Output {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

trait ProbeRunner {
    fn os_release(&self) -> impl Future<Output = Result<Vec<u8>, ()>>;
    fn run(&self, probe: Probe, timeout: Duration) -> impl Future<Output = Result<Output, ()>>;
}

struct LocalRunner;
impl ProbeRunner for LocalRunner {
    async fn os_release(&self) -> Result<Vec<u8>, ()> {
        tokio::task::spawn_blocking(read_os_release)
            .await
            .map_err(|_| ())?
    }
    async fn run(&self, probe: Probe, timeout: Duration) -> Result<Output, ()> {
        let (program, argv) = probe.argv();
        capture(command(program, &argv), timeout).await
    }
}

fn command(program: &str, argv: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .args(argv)
        .env_clear()
        .envs(ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn bounded_read(reader: impl AsyncRead + Unpin) -> Result<Vec<u8>, ()> {
    let mut bytes = Vec::new();
    reader
        .take(PIPE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|_| ())?;
    if bytes.len() as u64 > PIPE_LIMIT {
        return Err(());
    }
    Ok(bytes)
}

async fn capture(mut command: Command, timeout: Duration) -> Result<Output, ()> {
    let mut child = command.spawn().map_err(|_| ())?;
    let stdout = child.stdout.take().ok_or(())?;
    let stderr = child.stderr.take().ok_or(())?;
    let result = tokio::time::timeout(timeout, async {
        let (stdout, stderr, status) =
            tokio::try_join!(bounded_read(stdout), bounded_read(stderr), async {
                child.wait().await.map_err(|_| ())
            })?;
        Ok::<Output, ()>(Output {
            code: status.code(),
            stdout,
            stderr,
        })
    })
    .await;
    match result {
        Ok(Ok(output)) => Ok(output),
        _ => {
            let _ = child.start_kill();
            Err(())
        }
    }
}

#[cfg(target_os = "linux")]
fn read_os_release() -> Result<Vec<u8>, ()> {
    use std::{
        fs::{self, OpenOptions},
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    // All ancestors and the file must be root-owned and not group/world writable.
    // NOFOLLOW and NONBLOCK prevent final-link substitution and FIFO blocking.
    for path in ["/", "/usr", "/usr/lib", "/usr/lib/os-release"] {
        let meta = fs::symlink_metadata(path).map_err(|_| ())?;
        if meta.file_type().is_symlink() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return Err(());
        }
        if path != "/usr/lib/os-release" && !meta.is_dir() {
            return Err(());
        }
        if path == "/usr/lib/os-release" && (!meta.is_file() || meta.len() > 16_384) {
            return Err(());
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(0x20000 | 0x800)
        .open("/usr/lib/os-release")
        .map_err(|_| ())?;
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o022 != 0 || meta.len() > 16_384 {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(16_385).read_to_end(&mut bytes).map_err(|_| ())?;
    if bytes.len() > 16_384 {
        return Err(());
    }
    Ok(bytes)
}
#[cfg(not(target_os = "linux"))]
fn read_os_release() -> Result<Vec<u8>, ()> {
    Err(())
}

fn os_status(bytes: &[u8]) -> &'static str {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return "malformed";
    };
    if bytes.len() > 16_384 || !text.is_ascii() {
        return "malformed";
    }
    let mut id = None;
    let mut version = None;
    for line in text.lines() {
        for (prefix, field) in [("ID=", &mut id), ("VERSION_ID=", &mut version)] {
            if let Some(value) = line.strip_prefix(prefix) {
                if field.is_some() {
                    return "malformed";
                }
                *field = Some(value);
            }
        }
    }
    match (id, version) {
        (Some("debian" | "\"debian\"" | "'debian'"), Some("13" | "\"13\"" | "'13'")) => "debian13",
        (Some(_), Some(_)) => "unsupported",
        _ => "malformed",
    }
}

fn check(id: &'static str, status: &'static str, description: &'static str) -> DoctorCheck {
    DoctorCheck {
        id,
        status,
        description,
        required_role: "local_admin",
        hint: "Current machine only; inspect the selected host separately; no installation or service changes performed",
    }
}

fn unit_name(name: &str) -> bool {
    name.len() <= 240
        && name.starts_with("dutkit-")
        && name.ends_with(".service")
        && name.strip_suffix(".service").is_some_and(|stem| {
            stem.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

fn version_ok(bytes: &[u8], prefix: &str) -> bool {
    if bytes.len() > 4096 || !bytes.is_ascii() {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    text.lines()
        .next()
        .and_then(|line| line.strip_prefix(prefix))
        .and_then(|rest| rest.split([' ', ',', ')']).next())
        .is_some_and(|version| {
            !version.is_empty()
                && version.len() <= 64
                && version.bytes().next().is_some_and(|b| b.is_ascii_digit())
                && version
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
        })
}

/// Explicit opt-in only. Reports THIS machine against the selected host's needs.
/// Static descriptions never echo process output, paths, units or configuration.
pub async fn checks(plan: &ReviewablePlan) -> Vec<DoctorCheck> {
    checks_with(plan, &LocalRunner).await
}

async fn checks_with(plan: &ReviewablePlan, runner: &impl ProbeRunner) -> Vec<DoctorCheck> {
    checks_with_budget(plan, runner, TOTAL_TIMEOUT).await
}

async fn checks_with_budget(
    plan: &ReviewablePlan,
    runner: &impl ProbeRunner,
    budget: Duration,
) -> Vec<DoctorCheck> {
    let deadline = Instant::now() + budget.min(TOTAL_TIMEOUT);
    let os = tokio::time::timeout_at(deadline, runner.os_release())
        .await
        .unwrap_or(Err(()));
    let mut checks = vec![match os {
        Ok(bytes) => match os_status(&bytes) {
            "debian13" => check("target_os", "pass", "Current machine reports Debian 13"),
            "unsupported" => check(
                "target_os",
                "fail",
                "Current machine is not the supported Debian 13 target",
            ),
            _ => check(
                "target_os",
                "fail",
                "Current machine OS metadata is malformed",
            ),
        },
        Err(()) => check(
            "target_os",
            "skipped",
            "Trusted current-machine OS metadata unavailable",
        ),
    }];
    let mut probes = vec![
        ("ssh_version", Probe::SshVersion),
        ("systemd_version", Probe::SystemdVersion),
    ];
    for (package, id) in PACKAGES {
        if plan
            .required_packages
            .iter()
            .any(|required| required == package)
        {
            probes.push((id, Probe::Package(package)));
        }
    }
    if plan
        .required_packages
        .iter()
        .any(|required| !PACKAGES.iter().any(|(p, _)| p == required))
    {
        checks.push(check(
            "packages_services",
            "fail",
            "Plan includes an unsupported package requirement",
        ));
    }
    for step in plan
        .ssh_steps()
        .filter(|step| !step.interactive && step.jump.is_none())
    {
        let unit = format!(
            "dutkit-{}-{}.service",
            step.route.as_str(),
            step.access.id.as_str()
        );
        if unit_name(&unit)
            && plan
                .files
                .iter()
                .any(|file| file.path == format!("systemd/{unit}"))
        {
            probes.push(("local_service", Probe::Service(unit)));
        } else {
            checks.push(check(
                "local_service",
                "fail",
                "Generated service name is not allowed",
            ));
        }
    }
    for (id, probe) in probes {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let output = if remaining.is_zero() {
            Err(())
        } else {
            tokio::time::timeout(
                remaining.min(COMMAND_TIMEOUT),
                runner.run(probe.clone(), remaining.min(COMMAND_TIMEOUT)),
            )
            .await
            .unwrap_or(Err(()))
        };
        checks.push(match output {
            Err(()) => check(
                id,
                "skipped",
                "Read-only local probe unavailable, over limit or timed out",
            ),
            Ok(output) => interpret(id, &probe, &output),
        });
    }
    checks
}

fn interpret(id: &'static str, probe: &Probe, output: &Output) -> DoctorCheck {
    match probe {
        Probe::SshVersion | Probe::SystemdVersion => {
            let valid = match probe {
                Probe::SshVersion => version_ok(&output.stderr, "OpenSSH_"),
                _ => version_ok(&output.stdout, "systemd "),
            };
            if output.code == Some(0) && valid {
                check(
                    id,
                    "pass",
                    "Recognized local binary version; compatibility not asserted",
                )
            } else {
                check(id, "warn", "Local binary version could not be recognized")
            }
        }
        Probe::Package(_) => {
            if output.code == Some(0) && output.stdout == b"installed\n" {
                check(
                    id,
                    "pass",
                    "Required package is installed on current machine",
                )
            } else if output.code == Some(1)
                || (output.code == Some(0)
                    && matches!(
                        output.stdout.as_slice(),
                        b"config-files\n" | b"not-installed\n"
                    ))
            {
                check(
                    id,
                    "fail",
                    "Required package not installed on current machine",
                )
            } else {
                check(
                    id,
                    "warn",
                    "Required package installation could not be confirmed",
                )
            }
        }
        Probe::Service(_) => match (output.code, output.stdout.as_slice()) {
            (Some(0), b"active\n") => check(
                id,
                "pass",
                "Generated unit is active on current machine; transport health not asserted",
            ),
            (Some(3), b"failed\n") => {
                check(id, "fail", "Generated unit is failed; no restart attempted")
            }
            (Some(3), b"inactive\n") => {
                check(id, "warn", "Generated unit is inactive; no start attempted")
            }
            (Some(3), b"activating\n" | b"deactivating\n") => {
                check(id, "warn", "Generated unit is transitioning")
            }
            (Some(4), b"unknown\n") => check(
                id,
                "warn",
                "Generated unit is unknown to current systemd manager",
            ),
            _ => check(
                id,
                "skipped",
                "Current systemd manager or unit state unavailable",
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        os: Result<Vec<u8>, ()>,
        calls: RefCell<Vec<Probe>>,
        failed: bool,
    }
    impl ProbeRunner for Fake {
        async fn os_release(&self) -> Result<Vec<u8>, ()> {
            self.os.clone()
        }
        async fn run(&self, probe: Probe, timeout: Duration) -> Result<Output, ()> {
            assert!(timeout <= COMMAND_TIMEOUT);
            self.calls.borrow_mut().push(probe.clone());
            if self.failed {
                return Err(());
            }
            let (code, stdout, stderr) = match probe {
                Probe::SshVersion => (0, "", "OpenSSH_10.0p2 Debian-7, OpenSSL 3.5.1\n"),
                Probe::SystemdVersion => (0, "systemd 257 (257.8-1)\n+PAM\n", ""),
                Probe::Package(_) => (0, "installed\n", ""),
                Probe::Service(_) => (3, "inactive\n", ""),
            };
            Ok(Output {
                code: Some(code),
                stdout: stdout.as_bytes().to_vec(),
                stderr: stderr.as_bytes().to_vec(),
            })
        }
    }

    fn plan() -> ReviewablePlan {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("topology.toml");
        super::super::create_draft(&file).unwrap();
        super::super::load_plan(&file, "compute").unwrap()
    }

    #[tokio::test]
    async fn fake_current_machine_reports_os_packages_versions_and_stopped_unit_honestly() {
        let runner = Fake {
            os: Ok(b"ID=debian\nVERSION_ID=\"13\"\n".to_vec()),
            calls: RefCell::default(),
            failed: false,
        };
        let checks = checks_with(&plan(), &runner).await;
        assert!(
            checks
                .iter()
                .any(|c| c.id == "target_os" && c.status == "pass")
        );
        assert!(
            checks
                .iter()
                .any(|c| c.id == "local_service" && c.status == "warn")
        );
        assert!(
            checks
                .iter()
                .filter(|c| c.id.starts_with("package_"))
                .all(|c| c.status == "pass")
        );
        assert!(
            runner
                .calls
                .borrow()
                .iter()
                .any(|p| matches!(p, Probe::Service(_)))
        );
        for check in checks {
            assert!(!check.hint.is_empty());
            assert!(!check.required_role.is_empty());
        }
    }

    #[tokio::test]
    async fn unavailable_probes_unsupported_os_and_injected_plan_data_are_redacted() {
        let mut plan = plan();
        plan.required_packages.push("SECRET; /evil".into());
        plan.files.push(dutkit_core::topology::PlannedFile {
            path: "systemd/evil.service".into(),
            contents: "SECRET".into(),
        });
        let runner = Fake {
            os: Ok(b"ID=other\nVERSION_ID=99\nPRETTY_NAME=SECRET\n".to_vec()),
            calls: RefCell::default(),
            failed: true,
        };
        let checks = checks_with(&plan, &runner).await;
        assert!(
            checks
                .iter()
                .any(|c| c.id == "target_os" && c.status == "fail")
        );
        assert!(checks.iter().any(|c| c.status == "skipped"));
        assert!(
            checks
                .iter()
                .any(|c| c.id == "packages_services" && c.status == "fail")
        );
        assert!(!serde_json::to_string(&checks).unwrap().contains("SECRET"));
        for probe in runner.calls.borrow().iter() {
            let (program, argv) = probe.argv();
            assert!(
                ["/usr/bin/ssh", "/usr/bin/systemctl", "/usr/bin/dpkg-query"].contains(&program)
            );
            assert!(
                !argv
                    .iter()
                    .any(|arg| arg.contains("SECRET") || arg.contains("evil"))
            );
        }
    }

    #[test]
    fn strict_os_version_and_unit_parsers_never_return_raw_data() {
        assert_eq!(os_status(b"ID=debian\nVERSION_ID=13\n"), "debian13");
        for bytes in [
            b"ID=debian\n".as_slice(),
            b"ID=debian\nID=other\nVERSION_ID=13\n",
            &[255],
        ] {
            assert_eq!(os_status(bytes), "malformed");
        }
        assert_eq!(os_status(b"ID=debian\nVERSION_ID=12\n"), "unsupported");
        assert!(version_ok(b"OpenSSH_10.0p1 Debian-1\n", "OpenSSH_"));
        assert!(!version_ok(b"SECRET", "OpenSSH_"));
        assert!(!version_ok(&vec![b'x'; 4097], "OpenSSH_"));
        for name in [
            "other.service",
            "dutkit-x;evil.service",
            "dutkit-../x.service",
        ] {
            assert!(!unit_name(name));
        }
        assert!(unit_name("dutkit-route-access.service"));
        assert!(unit_name("dutkit-Route-access_1.service"));
    }

    #[test]
    fn exact_allowlisted_arguments_and_clean_environment() {
        assert_eq!(Probe::SshVersion.argv(), ("/usr/bin/ssh", vec!["-V"]));
        assert_eq!(
            Probe::SystemdVersion.argv(),
            ("/usr/bin/systemctl", vec!["--version"])
        );
        assert_eq!(
            Probe::Package("tmux").argv(),
            (
                "/usr/bin/dpkg-query",
                vec!["-W", "-f=${db:Status-Status}\\n", "tmux"]
            )
        );
        let probe = Probe::Service("dutkit-route-access.service".into());
        assert_eq!(
            probe.argv(),
            (
                "/usr/bin/systemctl",
                vec!["is-active", "--", "dutkit-route-access.service"]
            )
        );
        let cmd = command("/usr/bin/ssh", &["-V"]);
        let env: Vec<_> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
            .collect();
        assert_eq!(
            env,
            vec![("LANG", "C"), ("LC_ALL", "C"), ("PATH", "/usr/bin:/bin")]
        );
        assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), vec!["-V"]);
    }

    #[test]
    fn state_results_do_not_confuse_stopped_or_missing_manager_with_healthy() {
        for (code, value, expected) in [
            (0, "active\n", "pass"),
            (3, "inactive\n", "warn"),
            (3, "failed\n", "fail"),
            (3, "activating\n", "warn"),
            (3, "deactivating\n", "warn"),
            (4, "unknown\n", "warn"),
            (1, "SECRET\n", "skipped"),
        ] {
            let output = Output {
                code: Some(code),
                stdout: value.as_bytes().to_vec(),
                stderr: b"SECRET".to_vec(),
            };
            let check = interpret(
                "test",
                &Probe::Service("dutkit-test.service".into()),
                &output,
            );
            assert_eq!(check.status, expected);
            assert!(!serde_json::to_string(&check).unwrap().contains("SECRET"));
        }
    }

    #[tokio::test]
    async fn pipe_reads_are_bounded_on_both_sides_of_limit() {
        assert_eq!(
            bounded_read(&vec![b'x'; PIPE_LIMIT as usize][..])
                .await
                .unwrap()
                .len(),
            PIPE_LIMIT as usize
        );
        assert!(
            bounded_read(&vec![b'x'; PIPE_LIMIT as usize + 1][..])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn whole_stage_budget_stops_starting_probes_after_expiry() {
        struct Hung(RefCell<usize>);
        impl ProbeRunner for Hung {
            async fn os_release(&self) -> Result<Vec<u8>, ()> {
                Err(())
            }
            async fn run(&self, _: Probe, timeout: Duration) -> Result<Output, ()> {
                *self.0.borrow_mut() += 1;
                assert!(timeout <= Duration::from_millis(30));
                std::future::pending().await
            }
        }
        let runner = Hung(RefCell::new(0));
        let checks = checks_with_budget(&plan(), &runner, Duration::from_millis(30)).await;
        assert_eq!(*runner.0.borrow(), 1);
        assert!(checks.iter().all(|c| c.status == "skipped"));
    }

    // Only the private reader is exercised with an owned script. Production's
    // runner cannot accept arbitrary executables. No host service is queried.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn owned_fixture_process_timeout_overflow_failure_and_environment() {
        let root = tempfile::tempdir().unwrap();
        let fixture = root.path().join("fixture.py");
        std::fs::write(&fixture, "import os,sys,time\nmode=sys.argv[1]\nif mode=='sleep': time.sleep(10)\nif mode=='overflow': os.write(2,b'x'*100000);time.sleep(10)\nif mode=='fail': sys.exit(7)\nif mode=='env': print(','.join(sorted(os.environ)))\n").unwrap();
        let path = fixture.to_str().unwrap();
        for mode in ["sleep", "overflow"] {
            let start = Instant::now();
            assert!(
                capture(
                    command("/usr/bin/python3", &[path, mode]),
                    Duration::from_millis(100)
                )
                .await
                .is_err()
            );
            assert!(start.elapsed() < Duration::from_secs(2));
        }
        assert_eq!(
            capture(
                command("/usr/bin/python3", &[path, "fail"]),
                COMMAND_TIMEOUT
            )
            .await
            .unwrap()
            .code,
            Some(7)
        );
        let output = capture(command("/usr/bin/python3", &[path, "env"]), COMMAND_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(output.stdout, b"LANG,LC_ALL,PATH\n");
        assert!(
            capture(command("/does-not-exist-owned-test", &[]), COMMAND_TIMEOUT)
                .await
                .is_err()
        );
    }
}
