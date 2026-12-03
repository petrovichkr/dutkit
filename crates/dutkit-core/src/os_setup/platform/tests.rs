use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

struct Fixture {
    dir: tempfile::TempDir,
    paths: Paths,
    profile: ComputeProfile,
}
fn profile() -> ComputeProfile {
    let mut text = "schema_version = 1\n".to_owned();
    for (host, role) in [
        ("gateway", "gateway"),
        ("compute", "compute"),
        ("workstation", "workstation"),
    ] {
        text.push_str(&format!("\n[[hosts]]\nid = '{host}'\nroles = ['{role}']\nssh_address = '{host}.example.test'\nssh_port = 22\nuser = 'dutkit'\nuid = 1000\n"));
    }
    for (id, from, to) in [
        ("machine", "compute", "gateway"),
        ("engineer", "workstation", "compute"),
    ] {
        text.push_str(&format!("\n[[ssh_access]]\nid = '{id}'\ninitiator = '{from}'\ntarget = '{to}'\nuser = '{id}'\nkey_file = '/home/dutkit/.ssh/{id}'\nknown_hosts_file = '/home/dutkit/.ssh/known_hosts'\n"));
    }
    text.push_str("\n[[routes]]\nid = 'lab'\nmode = 'lan'\ngateway = 'gateway'\ncompute = 'compute'\nworkstation = 'workstation'\nmcp_port = 8765\nagent_port = 18765\nmachine_access = 'machine'\nengineer_access = 'engineer'\n");
    ComputeProfile::from_topology(&Topology::parse(&text).unwrap(), "compute").unwrap()
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            root: dir.path().to_owned(),
            admin: rustix::process::geteuid().as_raw(),
            key_owner: rustix::process::geteuid().as_raw(),
        };
        let fixture = Self {
            dir,
            paths,
            profile: profile(),
        };
        for path in [
            "/etc/systemd/system",
            "/var/lib",
            "/usr/lib/systemd/system",
            "/usr/bin",
            "/home/dutkit/.ssh",
        ] {
            fixture.mkdir(path);
        }
        fixture.write(
            "/usr/lib/os-release",
            b"ID=debian\nVERSION_ID=\"13\"\n",
            0o644,
        );
        fixture.write(
            "/etc/passwd",
            b"root:x:0:0:root:/root:/bin/sh\ndutkit:x:1000:1000::/home/dutkit:/bin/sh\n",
            0o644,
        );
        fixture.write("/etc/nsswitch.conf", b"passwd: files systemd\n", 0o644);
        fixture.write(
            "/home/dutkit/.ssh/machine",
            b"NEVER READ THIS PRIVATE KEY",
            0o600,
        );
        fixture.write(
            "/home/dutkit/.ssh/known_hosts",
            b"NEVER READ HOST IDENTITIES",
            0o644,
        );
        for exe in ["systemctl", "dpkg-query", "ssh"] {
            fixture.write(
                &format!("/usr/bin/{exe}"),
                b"NOT EXECUTABLE TEST DATA",
                0o755,
            );
        }
        fixture
    }
    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path.trim_start_matches('/'))
    }
    fn mkdir(&self, path: &str) {
        std::fs::create_dir_all(self.path(path)).unwrap();
    }
    fn write(&self, path: &str, contents: &[u8], mode: u32) {
        std::fs::write(self.path(path), contents).unwrap();
        std::fs::set_permissions(self.path(path), std::fs::Permissions::from_mode(mode)).unwrap();
    }
    fn plan(&self, start: bool, driver: &mut Fake) -> Result<OsPlan> {
        plan(self.profile.clone(), start, driver, &self.paths)
    }
    fn apply(&self, plan: &OsPlan, driver: &mut Fake) -> Result<()> {
        apply(plan, driver, &self.paths)
    }
}

#[test]
fn uninstall_reviews_owned_unit_without_setup_prerequisites_or_effects() {
    let fixture = Fixture::new();
    let mut driver = Fake::default();
    let setup = fixture.plan(false, &mut driver).unwrap();
    fixture.apply(&setup, &mut driver).unwrap();
    driver.effects.clear();
    driver.packages.clear();
    std::fs::remove_file(fixture.path("/home/dutkit/.ssh/machine")).unwrap();
    let unit = fixture.path(&format!("{UNIT_ROOT}/{}", fixture.profile.unit.as_str()));
    let manifest = fixture.path(&format!("{STATE_ROOT}/{MANIFEST}"));
    let before = [&unit, &manifest].map(|path| std::fs::read(path).unwrap());

    let plan = uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
    let review = plan.review();
    assert!(review.owned);
    assert_eq!(
        review.actions,
        [
            UninstallAction::RemoveUnit,
            UninstallAction::DaemonReload,
            UninstallAction::RemoveManifest
        ]
    );
    driver.observation = ServiceObservation::Loaded {
        active: ActiveState::Active,
        main_uid: Some(fixture.profile.uid),
    };
    let plan = uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
    let review = plan.review();
    assert_eq!(review.actions.first(), Some(&UninstallAction::StopUnit));
    assert!(driver.packages.is_empty() && driver.effects.is_empty());
    assert_eq!(
        [&unit, &manifest].map(|path| std::fs::read(path).unwrap()),
        before
    );

    fixture.write(
        &format!("{STATE_ROOT}/{PENDING}"),
        b"keep intent intact",
        0o600,
    );
    assert!(matches!(
        uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths),
        Err(OsSetupError::NeedsRecovery)
    ));
}

#[test]
fn uninstall_does_not_claim_missing_or_byte_identical_foreign_unit() {
    let fixture = Fixture::new();
    let mut driver = Fake::default();
    let absent =
        uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
    let absent = absent.review();
    assert!(!absent.owned && absent.actions.is_empty());
    let path = format!("{UNIT_ROOT}/{}", fixture.profile.unit.as_str());
    fixture.write(&path, fixture.profile.contents.as_bytes(), 0o644);
    assert!(matches!(
        uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths),
        Err(OsSetupError::Conflict)
    ));
    assert_eq!(
        std::fs::read(fixture.path(&path)).unwrap(),
        fixture.profile.contents.as_bytes()
    );
    assert!(!fixture.path(STATE_ROOT).exists() && driver.effects.is_empty());
}

#[test]
fn uninstall_blocks_stale_review_and_retires_only_owned_unit() {
    let fixture = Fixture::new();
    let mut driver = Fake::default();
    let setup = fixture.plan(false, &mut driver).unwrap();
    fixture.apply(&setup, &mut driver).unwrap();
    let unit_path = fixture.path(&format!("{UNIT_ROOT}/{}", fixture.profile.unit.as_str()));
    driver.removing = Some(unit_path.clone());
    driver.effects.clear();
    let review =
        uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
    driver.observation = ServiceObservation::Loaded {
        active: ActiveState::Active,
        main_uid: Some(fixture.profile.uid),
    };
    assert_eq!(
        uninstall_apply(&review, &mut driver, &fixture.paths),
        Err(OsSetupError::StalePlan)
    );
    assert!(driver.effects.is_empty() && unit_path.exists());
    let active =
        uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
    assert_ne!(review.digest(), active.digest());
    uninstall_apply(&active, &mut driver, &fixture.paths).unwrap();
    assert_eq!(
        driver.effects,
        [ServiceEffect::Stop, ServiceEffect::DaemonReload]
    );
    assert!(!unit_path.exists());
    assert!(fixture.path(&format!("{STATE_ROOT}/{RETIRED}")).is_file());
    assert!(!fixture.path(&format!("{STATE_ROOT}/{MANIFEST}")).exists());
    assert!(!fixture.path(&format!("{STATE_ROOT}/{PENDING}")).exists());
    let noop = uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
    assert!(noop.review().actions.is_empty());
    uninstall_apply(&noop, &mut driver, &fixture.paths).unwrap();
    assert_eq!(driver.effects.len(), 2);
}

#[test]
fn uninstall_unknown_stop_or_reload_never_reissues_the_effect() {
    for effect in [ServiceEffect::Stop, ServiceEffect::DaemonReload] {
        let fixture = Fixture::new();
        let mut driver = Fake::default();
        let setup = fixture.plan(true, &mut driver).unwrap();
        fixture.apply(&setup, &mut driver).unwrap();
        driver.removing =
            Some(fixture.path(&format!("{UNIT_ROOT}/{}", fixture.profile.unit.as_str())));
        driver.effects.clear();
        driver.fail = Some(effect);
        let plan =
            uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths).unwrap();
        assert_eq!(
            uninstall_apply(&plan, &mut driver, &fixture.paths),
            Err(OsSetupError::NeedsRecovery)
        );
        assert!(matches!(
            fixture.plan(false, &mut driver),
            Err(OsSetupError::NeedsRecovery)
        ));
        assert!(matches!(
            uninstall_plan(fixture.profile.clone(), false, &mut driver, &fixture.paths),
            Err(OsSetupError::NeedsRecovery)
        ));
        let blocked =
            uninstall_plan(fixture.profile.clone(), true, &mut driver, &fixture.paths).unwrap();
        assert!(!blocked.can_apply());
        if effect == ServiceEffect::Stop {
            driver.observation = ServiceObservation::Loaded {
                active: ActiveState::Inactive,
                main_uid: None,
            };
            driver.fail = None;
            let recovery =
                uninstall_plan(fixture.profile.clone(), true, &mut driver, &fixture.paths).unwrap();
            assert!(recovery.can_apply());
            uninstall_apply(&recovery, &mut driver, &fixture.paths).unwrap();
            assert_eq!(
                driver.effects,
                [ServiceEffect::Stop, ServiceEffect::DaemonReload]
            );
        } else {
            driver.observation = ServiceObservation::Missing;
            let still_blocked =
                uninstall_plan(fixture.profile.clone(), true, &mut driver, &fixture.paths).unwrap();
            assert!(!still_blocked.can_apply());
            assert_eq!(
                driver.effects,
                [ServiceEffect::Stop, ServiceEffect::DaemonReload]
            );
        }
    }
}

struct Fake {
    observation: ServiceObservation,
    effects: Vec<ServiceEffect>,
    packages: Vec<RequiredPackage>,
    missing: Option<RequiredPackage>,
    fail: Option<ServiceEffect>,
    change_on_reload: Option<PathBuf>,
    create_state_on_observe: Option<PathBuf>,
    replace_pending_on_reload: Option<PathBuf>,
    recreate_generator_on_reload: Option<PathBuf>,
    generator_shadow: bool,
    removing: Option<PathBuf>,
}
impl Default for Fake {
    fn default() -> Self {
        Self {
            observation: ServiceObservation::Missing,
            effects: vec![],
            packages: vec![],
            missing: None,
            fail: None,
            change_on_reload: None,
            create_state_on_observe: None,
            replace_pending_on_reload: None,
            recreate_generator_on_reload: None,
            generator_shadow: false,
            removing: None,
        }
    }
}
impl LocalServiceDriver for Fake {
    fn systemd_available(&mut self) -> Result<()> {
        Ok(())
    }
    fn package_installed(&mut self, package: RequiredPackage) -> Result<()> {
        self.packages.push(package);
        if self.missing == Some(package) {
            Err(OsSetupError::Preconditions)
        } else {
            Ok(())
        }
    }
    fn observe(&mut self, _: &UnitName) -> Result<ServiceObservation> {
        if let Some(path) = self.create_state_on_observe.take() {
            std::fs::create_dir(&path).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
            std::fs::write(path.join("foreign"), b"preserve").unwrap();
        }
        Ok(self.observation.clone())
    }
    fn observe_removal(&mut self, _: &UnitName) -> Result<RemovalService> {
        Ok(match self.observation {
            ServiceObservation::Missing => RemovalService::Missing,
            ServiceObservation::Loaded {
                active: ActiveState::Inactive,
                ..
            } => RemovalService::Inactive,
            ServiceObservation::Loaded {
                active: ActiveState::Active,
                main_uid,
            } => RemovalService::Active {
                pid: 42,
                uid: main_uid.unwrap(),
            },
        })
    }
    fn effect(&mut self, effect: ServiceEffect, unit: &UnitName) -> Result<()> {
        self.effects.push(effect);
        if self.fail == Some(effect) {
            return Err(OsSetupError::NeedsRecovery);
        }
        if effect == ServiceEffect::DaemonReload {
            if self.removing.as_ref().is_some_and(|path| !path.exists()) {
                self.observation = ServiceObservation::Missing;
                return Ok(());
            }
            if let Some(path) = &self.change_on_reload {
                std::fs::write(path, b"passwd: sss files\n").unwrap();
            }
            if let Some(state) = &self.replace_pending_on_reload {
                std::fs::rename(
                    state.join(PENDING),
                    state.parent().unwrap().join("moved-pending"),
                )
                .unwrap();
                symlink("/foreign-never-unlink", state.join(PENDING)).unwrap();
            }
            if let Some(generator) = &self.recreate_generator_on_reload {
                std::fs::rename(generator, generator.with_extension("previous")).unwrap();
                std::fs::create_dir(generator).unwrap();
                if self.generator_shadow {
                    std::fs::write(generator.join(unit.as_str()), b"foreign generator unit")
                        .unwrap();
                }
            }
        }
        self.observation = ServiceObservation::Loaded {
            active: if effect == ServiceEffect::Start {
                ActiveState::Active
            } else {
                ActiveState::Inactive
            },
            main_uid: (effect == ServiceEffect::Start).then_some(1000),
        };
        Ok(())
    }
}

#[test]
fn reload_can_recreate_trusted_generators_but_never_introduce_a_selected_shadow() {
    for shadow in [false, true] {
        let f = Fixture::new();
        f.mkdir("/run/systemd/generator");
        let mut driver = Fake {
            recreate_generator_on_reload: Some(f.path("/run/systemd/generator")),
            generator_shadow: shadow,
            ..Fake::default()
        };
        let p = f.plan(true, &mut driver).unwrap();
        if shadow {
            assert_eq!(f.apply(&p, &mut driver), Err(OsSetupError::NeedsRecovery));
            assert_eq!(driver.effects, [ServiceEffect::DaemonReload]);
        } else {
            f.apply(&p, &mut driver).unwrap();
            assert_eq!(
                driver.effects,
                [ServiceEffect::DaemonReload, ServiceEffect::Start]
            );
        }
    }
}

#[test]
fn special_files_are_rejected_by_metadata_pin_before_an_io_open() {
    let f = Fixture::new();
    let parent = File::open(f.dir.path()).unwrap();
    fs::mkfifoat(&parent, "fifo", Mode::from_bits_truncate(0o600)).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(f.dir.path().join("socket")).unwrap();
    std::fs::create_dir(f.dir.path().join("directory")).unwrap();
    symlink("fifo", f.dir.path().join("link")).unwrap();
    for name in ["fifo", "socket", "directory", "link"] {
        assert!(matches!(
            pin_regular(&parent, name, f.paths.admin, None, 1024),
            Err(OsSetupError::Conflict)
        ));
        assert!(matches!(
            read_file(&parent, name, f.paths.admin, None, 1024),
            Err(OsSetupError::Conflict)
        ));
    }
}

#[test]
fn reopening_uses_the_retained_regular_inode_not_a_replacement_fifo() {
    let f = Fixture::new();
    f.write("/approved", b"approved private fixture", 0o600);
    let parent = File::open(f.dir.path()).unwrap();
    let (pinned, old) = pin_regular(&parent, "approved", f.paths.admin, Some(0o600), 1024).unwrap();
    std::fs::rename(f.path("/approved"), f.path("/retained")).unwrap();
    fs::mkfifoat(&parent, "approved", Mode::from_bits_truncate(0o600)).unwrap();
    std::fs::set_permissions(f.path("/retained"), std::fs::Permissions::from_mode(0o400)).unwrap();
    assert!(matches!(
        reopen_regular(&pinned, &old),
        Err(OsSetupError::Preconditions)
    ));
    // With current metadata of the pinned regular fixture, reopening remains
    // regular and reads its original bytes, never the substituted FIFO name.
    let current = Stamp::of(&pinned, None).unwrap();
    let mut readable = reopen_regular(&pinned, &current).unwrap();
    assert!(readable.metadata().unwrap().is_file());
    let mut contents = Vec::new();
    readable.read_to_end(&mut contents).unwrap();
    assert_eq!(contents, b"approved private fixture");
}

#[test]
fn pending_name_replacement_is_preserved_instead_of_unlinked() {
    let f = Fixture::new();
    let mut driver = Fake {
        replace_pending_on_reload: Some(f.path(STATE_ROOT)),
        ..Fake::default()
    };
    let p = f.plan(false, &mut driver).unwrap();
    assert_eq!(f.apply(&p, &mut driver), Err(OsSetupError::NeedsRecovery));
    assert!(
        std::fs::symlink_metadata(f.path(&format!("{STATE_ROOT}/{PENDING}")))
            .unwrap()
            .is_symlink()
    );
    assert!(f.path("/var/lib/moved-pending").exists());
}

#[test]
fn concurrent_foreign_state_creation_is_not_adopted() {
    let f = Fixture::new();
    let mut driver = Fake::default();
    let p = f.plan(false, &mut driver).unwrap();
    driver.create_state_on_observe = Some(f.path(STATE_ROOT));
    assert_eq!(f.apply(&p, &mut driver), Err(OsSetupError::StalePlan));
    assert_eq!(
        std::fs::read(f.path(&format!("{STATE_ROOT}/foreign"))).unwrap(),
        b"preserve"
    );
    assert_eq!(std::fs::read_dir(f.path(STATE_ROOT)).unwrap().count(), 1);
    assert!(driver.effects.is_empty());
}

#[test]
fn prerequisite_drift_during_reload_prevents_start_and_keeps_journal() {
    let f = Fixture::new();
    let mut driver = Fake {
        change_on_reload: Some(f.path("/etc/nsswitch.conf")),
        ..Fake::default()
    };
    let p = f.plan(true, &mut driver).unwrap();
    assert_eq!(f.apply(&p, &mut driver), Err(OsSetupError::NeedsRecovery));
    assert_eq!(driver.effects, [ServiceEffect::DaemonReload]);
    assert!(f.path(&format!("{STATE_ROOT}/{PENDING}")).exists());
}

#[test]
fn private_fixture_install_repeat_manual_stop_and_explicit_start() {
    let f = Fixture::new();
    let mut driver = Fake::default();
    let p = f.plan(false, &mut driver).unwrap();
    assert_eq!(p.actions(), [OsAction::InstallUnit, OsAction::DaemonReload]);
    assert!(!f.path(STATE_ROOT).exists(), "review must not create state");
    f.apply(&p, &mut driver).unwrap();
    assert_eq!(driver.effects, [ServiceEffect::DaemonReload]);
    assert_eq!(
        std::fs::read(f.path(&format!("{UNIT_ROOT}/{}", f.profile.unit.as_str()))).unwrap(),
        f.profile.contents.as_bytes()
    );
    let before = std::fs::metadata(f.path(&format!("{STATE_ROOT}/{MANIFEST}"))).unwrap();
    let p = f.plan(false, &mut driver).unwrap();
    assert!(p.actions().is_empty());
    f.apply(&p, &mut driver).unwrap();
    assert_eq!(driver.effects.len(), 1);
    assert_eq!(
        std::fs::metadata(f.path(&format!("{STATE_ROOT}/{MANIFEST}")))
            .unwrap()
            .mtime_nsec(),
        before.mtime_nsec()
    );
    let p = f.plan(true, &mut driver).unwrap();
    assert_eq!(p.actions(), [OsAction::Start]);
    f.apply(&p, &mut driver).unwrap();
    assert_eq!(
        driver.effects,
        [ServiceEffect::DaemonReload, ServiceEffect::Start]
    );
    assert!(f.plan(true, &mut driver).unwrap().actions().is_empty());
    driver.observation = ServiceObservation::Loaded {
        active: ActiveState::Inactive,
        main_uid: None,
    };
    assert!(
        f.plan(false, &mut driver).unwrap().actions().is_empty(),
        "operator stop must be preserved"
    );
}

#[test]
fn missing_tmux_is_not_ignored_and_keys_are_only_metadata() {
    let f = Fixture::new();
    let mut driver = Fake {
        missing: Some(RequiredPackage::Tmux),
        ..Fake::default()
    };
    assert!(matches!(
        f.plan(false, &mut driver),
        Err(OsSetupError::Preconditions)
    ));
    assert!(driver.packages.contains(&RequiredPackage::Tmux));
    assert!(!f.path(STATE_ROOT).exists());
    driver.missing = None;
    let p = f.plan(false, &mut driver).unwrap();
    let mut review = p.review();
    let serialized = review.to_string();
    assert!(!serialized.contains("NEVER READ"));
    assert!(!serialized.contains("dutkit/.ssh"));
    // Decimal UID digits can legitimately occur inside a hexadecimal digest.
    let fields = review.as_object_mut().unwrap();
    for key in ["plan_digest", "unit_sha256"] {
        let value = fields.remove(key).unwrap();
        let digest = value.as_str().unwrap();
        assert_eq!(digest.len(), 64);
        assert!(
            digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
    }
    assert!(!review.to_string().contains("1000"));
}

#[test]
fn account_policy_and_identity_fail_closed_without_nss_or_network() {
    for (nss, passwd) in [
        ("passwd: sss files\n", "dutkit:x:1000:1000::/:/bin/sh\n"),
        (
            "passwd: files [SUCCESS=continue] systemd\n",
            "dutkit:x:1000:1000::/:/bin/sh\n",
        ),
        (
            "passwd: files\npasswd: files\n",
            "dutkit:x:1000:1000::/:/bin/sh\n",
        ),
        ("passwd: files\n", "other:x:1000:1000::/:/bin/sh\n"),
        ("passwd: files\n", "dutkit:x:0:0::/:/bin/sh\n"),
        (
            "passwd: files\n",
            "dutkit:x:1000:1000::/:/bin/sh\nother:x:1000:1000::/:/bin/sh\n",
        ),
    ] {
        assert_eq!(
            validate_account(nss.as_bytes(), passwd.as_bytes(), "dutkit", 1000),
            Err(OsSetupError::Preconditions)
        );
    }
    assert!(
        validate_account(
            b"passwd: files systemd\n",
            b"dutkit:x:1000:1000::/:/bin/sh\n",
            "dutkit",
            1000
        )
        .is_ok()
    );
}

#[test]
fn stale_key_or_prerequisite_approval_has_no_writes() {
    let f = Fixture::new();
    let mut driver = Fake::default();
    let p = f.plan(false, &mut driver).unwrap();
    f.write("/home/dutkit/.ssh/machine", b"changed", 0o600);
    assert_eq!(f.apply(&p, &mut driver), Err(OsSetupError::StalePlan));
    assert!(!f.path(STATE_ROOT).exists());
    assert!(driver.effects.is_empty());
}

#[test]
fn foreign_identical_unit_mask_dropins_and_shadow_are_never_adopted() {
    for target in [
        "/etc/systemd/system/dutkit-lab-machine.service",
        "/usr/lib/systemd/system/dutkit-lab-machine.service",
        "/etc/systemd/system/service.d",
        "/etc/systemd/system/dutkit-.service.d",
        "/etc/systemd/system/dutkit-lab-.service.d",
        "/etc/systemd/system/dutkit-lab-machine.service.d",
    ] {
        let f = Fixture::new();
        if target.ends_with(".d") {
            f.mkdir(target);
        } else {
            f.write(target, f.profile.contents.as_bytes(), 0o644);
        }
        assert!(f.plan(false, &mut Fake::default()).is_err(), "{target}");
        assert!(!f.path(STATE_ROOT).exists());
    }
    let f = Fixture::new();
    symlink(
        "/dev/null",
        f.path("/etc/systemd/system/dutkit-lab-machine.service"),
    )
    .unwrap();
    assert!(f.plan(false, &mut Fake::default()).is_err());
}

#[test]
fn hardlinks_key_modes_and_unsafe_ancestors_are_rejected() {
    for mode in [0o644, 0o660, 0o400, 0o1600] {
        let f = Fixture::new();
        f.write("/home/dutkit/.ssh/machine", b"data", mode);
        assert!(f.plan(false, &mut Fake::default()).is_err());
    }
    let f = Fixture::new();
    std::fs::hard_link(
        f.path("/home/dutkit/.ssh/machine"),
        f.path("/home/dutkit/.ssh/link"),
    )
    .unwrap();
    assert!(f.plan(false, &mut Fake::default()).is_err());
    let f = Fixture::new();
    std::fs::set_permissions(
        f.path("/home/dutkit"),
        std::fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    assert!(f.plan(false, &mut Fake::default()).is_err());
}

#[test]
fn unknown_effect_blocks_normal_replay_and_preserves_intent() {
    for effect in [ServiceEffect::DaemonReload, ServiceEffect::Start] {
        let f = Fixture::new();
        let mut driver = Fake {
            fail: Some(effect),
            ..Fake::default()
        };
        let p = f.plan(true, &mut driver).unwrap();
        assert_eq!(f.apply(&p, &mut driver), Err(OsSetupError::NeedsRecovery));
        let pending = std::fs::read(f.path(&format!("{STATE_ROOT}/{PENDING}"))).unwrap();
        assert!(
            String::from_utf8_lossy(&pending).contains(if effect == ServiceEffect::Start {
                "\"start\""
            } else {
                "\"daemon_reload\""
            })
        );
        let count = driver.effects.len();
        assert!(matches!(
            f.plan(true, &mut driver),
            Err(OsSetupError::NeedsRecovery)
        ));
        assert_eq!(driver.effects.len(), count);
    }
}

#[test]
fn owned_manifest_unit_mode_or_identity_drift_is_conflict() {
    for drift in 0..4 {
        let f = Fixture::new();
        let mut driver = Fake::default();
        let p = f.plan(false, &mut driver).unwrap();
        f.apply(&p, &mut driver).unwrap();
        let path = "/etc/systemd/system/dutkit-lab-machine.service";
        match drift {
            0 => f.write(path, b"manually changed", 0o644),
            1 => std::fs::set_permissions(f.path(path), std::fs::Permissions::from_mode(0o600))
                .unwrap(),
            2 => {
                std::fs::remove_file(f.path(path)).unwrap();
                f.write(path, f.profile.contents.as_bytes(), 0o644);
            }
            _ => f.write(&format!("{STATE_ROOT}/{MANIFEST}"), b"{}", 0o600),
        }
        assert!(matches!(
            f.plan(false, &mut driver),
            Err(OsSetupError::Conflict)
        ));
    }
}

#[test]
fn directory_lock_blocks_live_writer_without_creating_a_lock_file() {
    let f = Fixture::new();
    let mut driver = Fake::default();
    let p = f.plan(false, &mut driver).unwrap();
    f.apply(&p, &mut driver).unwrap();
    let _held = Anchors::open(&f.paths).unwrap();
    assert!(matches!(
        f.plan(false, &mut driver),
        Err(OsSetupError::NeedsRecovery)
    ));
    assert_eq!(std::fs::read_dir(f.path(STATE_ROOT)).unwrap().count(), 1);
}

#[test]
fn directory_lock_releases_while_inherited_descriptor_remains_open() {
    let f = Fixture::new();
    let mut driver = Fake::default();
    let plan = f.plan(false, &mut driver).unwrap();
    f.apply(&plan, &mut driver).unwrap();
    let held = Anchors::open(&f.paths).unwrap();
    let inherited = held.state.as_ref().unwrap().try_clone().unwrap();
    assert!(matches!(
        f.plan(false, &mut driver),
        Err(OsSetupError::NeedsRecovery)
    ));
    drop(held);

    f.plan(false, &mut driver).unwrap();
    drop(inherited);
}

#[test]
fn typed_approval_cannot_be_missing_or_borrowed_from_another_plan() {
    let f = Fixture::new();
    let mut driver = Fake::default();
    let p = f.plan(false, &mut driver).unwrap();
    let other = f.plan(true, &mut driver).unwrap();
    assert_eq!(
        crate::os_setup::apply(&p, None, &mut driver),
        Err(OsSetupError::Declined)
    );
    assert_eq!(
        crate::os_setup::apply(&p, Some(OsApproval::for_plan(&other)), &mut driver),
        Err(OsSetupError::Declined)
    );
    assert!(!f.path(STATE_ROOT).exists());
    assert!(driver.effects.is_empty());
}

#[test]
fn owned_generated_change_pending_state_and_foreign_state_directory_are_preserved() {
    let mut f = Fixture::new();
    let mut driver = Fake::default();
    let p = f.plan(false, &mut driver).unwrap();
    f.apply(&p, &mut driver).unwrap();
    f.profile.contents.push_str("# changed plan\n");
    assert!(matches!(
        f.plan(false, &mut driver),
        Err(OsSetupError::Conflict)
    ));
    let f = Fixture::new();
    f.mkdir(STATE_ROOT);
    std::fs::set_permissions(f.path(STATE_ROOT), std::fs::Permissions::from_mode(0o700)).unwrap();
    f.write(
        &format!("{STATE_ROOT}/{PENDING}"),
        b"{\"schema\":1,\"intent\":\"unknown\"}",
        0o600,
    );
    assert!(matches!(
        f.plan(false, &mut Fake::default()),
        Err(OsSetupError::NeedsRecovery)
    ));
    assert!(f.path(&format!("{STATE_ROOT}/{PENDING}")).exists());
    assert!(
        !f.path("/etc/systemd/system/dutkit-lab-machine.service")
            .exists()
    );
}

#[test]
fn metadata_links_are_never_followed_or_unlinked() {
    let f = Fixture::new();
    symlink(
        f.path("/home/dutkit/.ssh/known_hosts"),
        f.path("/home/dutkit/.ssh/linked"),
    )
    .unwrap();
    let mut profile = f.profile.clone();
    profile.known_hosts = "/home/dutkit/.ssh/linked".into();
    assert!(plan(profile, false, &mut Fake::default(), &f.paths).is_err());
    assert!(
        std::fs::symlink_metadata(f.path("/home/dutkit/.ssh/linked"))
            .unwrap()
            .is_symlink()
    );
    let f = Fixture::new();
    symlink(f.path("/home/dutkit"), f.path(STATE_ROOT)).unwrap();
    assert!(f.plan(false, &mut Fake::default()).is_err());
    assert!(
        std::fs::symlink_metadata(f.path(STATE_ROOT))
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn dangling_boot_links_and_foreign_aliases_cannot_be_activated_by_publication() {
    for (directory, name) in [
        (
            "/etc/systemd/system/multi-user.target.wants",
            "dutkit-lab-machine.service",
        ),
        (
            "/usr/lib/systemd/system/other.service.requires",
            "dutkit-lab-machine.service",
        ),
        ("/etc/systemd/system", "foreign-alias.service"),
    ] {
        let f = Fixture::new();
        f.mkdir(directory);
        let link = f.path(&format!("{directory}/{name}"));
        symlink("/etc/systemd/system/dutkit-lab-machine.service", &link).unwrap();
        assert!(matches!(
            f.plan(false, &mut Fake::default()),
            Err(OsSetupError::Conflict)
        ));
        assert!(std::fs::symlink_metadata(link).unwrap().is_symlink());
        assert!(!f.path(STATE_ROOT).exists());
    }
}

struct CrashDriver {
    inner: Fake,
    state: PathBuf,
    effect: ServiceEffect,
}
impl LocalServiceDriver for CrashDriver {
    fn systemd_available(&mut self) -> Result<()> {
        self.inner.systemd_available()
    }
    fn package_installed(&mut self, package: RequiredPackage) -> Result<()> {
        self.inner.package_installed(package)
    }
    fn observe(&mut self, unit: &UnitName) -> Result<ServiceObservation> {
        self.inner.observe(unit)
    }
    fn effect(&mut self, effect: ServiceEffect, unit: &UnitName) -> Result<()> {
        // Verify durable dispatch intent is visible BEFORE a fake dispatch/crash.
        let journal = std::fs::read(self.state.join(PENDING)).unwrap();
        let last = journal.split(|byte| *byte == b'\n').next_back().unwrap();
        let record: serde_json::Value = serde_json::from_slice(last).unwrap();
        assert_eq!(record["schema"], 1);
        assert_eq!(
            record["intent"],
            if effect == ServiceEffect::Start {
                "start"
            } else {
                "daemon_reload"
            }
        );
        if effect == self.effect {
            std::process::exit(91);
        }
        self.inner.effect(effect, unit)
    }
}

#[test]
fn process_crash_child() {
    // Test-only child entry. No production argv/env hooks or host driver exist.
    let Some(path) = std::env::var_os("DUTKIT_TEST_OS_SETUP_CRASH_ROOT") else {
        return;
    };
    let root = PathBuf::from(path);
    assert!(root.starts_with(std::env::temp_dir()));
    let paths = Paths {
        root: root.clone(),
        admin: rustix::process::geteuid().as_raw(),
        key_owner: rustix::process::geteuid().as_raw(),
    };
    let effect = if std::env::var_os("DUTKIT_TEST_OS_SETUP_CRASH_START").is_some() {
        ServiceEffect::Start
    } else {
        ServiceEffect::DaemonReload
    };
    let mut driver = CrashDriver {
        inner: Fake::default(),
        state: root.join(STATE_ROOT.trim_start_matches('/')),
        effect,
    };
    let p = plan(profile(), true, &mut driver, &paths).unwrap();
    apply(&p, &mut driver, &paths).unwrap();
    panic!("expected abrupt child exit");
}

#[test]
fn abrupt_child_exit_releases_lock_but_never_authorizes_replay() {
    for start in [false, true] {
        let f = Fixture::new();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "os_setup::platform::tests::process_crash_child",
                "--nocapture",
            ])
            .env("DUTKIT_TEST_OS_SETUP_CRASH_ROOT", f.dir.path());
        if start {
            command.env("DUTKIT_TEST_OS_SETUP_CRASH_START", "1");
        }
        let output = command.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(91),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let state = File::open(f.path(STATE_ROOT)).unwrap();
        fs::flock(&state, FlockOperation::NonBlockingLockExclusive).unwrap();
        drop(state);
        let mut driver = Fake::default();
        assert!(matches!(
            f.plan(true, &mut driver),
            Err(OsSetupError::NeedsRecovery)
        ));
        assert!(driver.effects.is_empty());
        assert!(f.path(&format!("{STATE_ROOT}/{PENDING}")).exists());
        assert!(
            f.path("/etc/systemd/system/dutkit-lab-machine.service")
                .exists()
        );
    }
}
