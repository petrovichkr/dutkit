use super::*;
use UninstallAction::{DaemonReload, RemoveManifest, RemoveUnit, StopUnit};

const JOURNAL_LIMIT: u64 = 16_384;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Stage {
    StopSent,
    Stopped,
    UnlinkIntent,
    Unlinked,
    ReloadSent,
    Reloaded,
    RetireIntent,
    Retired,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    uninstall_schema: u32,
    profile_hash: String,
    unit_dir: Stamp,
    state_dir: Stamp,
    unit: Stamp,
    manifest: Stamp,
    stop: bool,
}

impl Header {
    fn stages(&self) -> &[Stage] {
        let all = &[
            Stage::StopSent,
            Stage::Stopped,
            Stage::UnlinkIntent,
            Stage::Unlinked,
            Stage::ReloadSent,
            Stage::Reloaded,
            Stage::RetireIntent,
            Stage::Retired,
        ];
        if self.stop { all } else { &all[1..] }
    }
}

struct Journal {
    header: Header,
    stamp: Stamp,
    stage: Option<Stage>,
}

#[derive(PartialEq, Eq, Serialize)]
pub(in crate::os_setup) struct RemovalSnapshot {
    installation: Installation,
    lookup_roots: Vec<Stamp>,
    os_release: Stamp,
    executable: Stamp,
    service: RemovalService,
    journal: Option<Stamp>,
}

fn inspect_journal(anchors: &Anchors<'_>, profile: &ComputeProfile) -> Result<Journal> {
    let state = anchors.state.as_ref().ok_or(OsSetupError::NeedsRecovery)?;
    let (bytes, stamp) = read_file(
        state,
        PENDING,
        anchors.paths.admin,
        Some(0o600),
        JOURNAL_LIMIT,
    )?;
    let mut records = bytes
        .strip_suffix(b"\n")
        .ok_or(OsSetupError::NeedsRecovery)?
        .split(|byte| *byte == b'\n');
    let first = records.next().ok_or(OsSetupError::NeedsRecovery)?;
    let header: Header = serde_json::from_slice(first).map_err(|_| OsSetupError::NeedsRecovery)?;
    if header.uninstall_schema != 1
        || encode(&header)? != first
        || header.profile_hash != hash(&encode(profile)?)
        || header.unit_dir != Stamp::of(&anchors.units, None)?
        || header.state_dir != Stamp::of(state, None)?
        || header.unit.sha256.as_ref() != Some(&hash(profile.contents.as_bytes()))
    {
        return Err(OsSetupError::NeedsRecovery);
    }
    let mut stage = None;
    for (index, record) in records.enumerate() {
        let expected = *header
            .stages()
            .get(index)
            .ok_or(OsSetupError::NeedsRecovery)?;
        if encode(&expected)? != record {
            return Err(OsSetupError::NeedsRecovery);
        }
        stage = Some(expected);
    }
    Ok(Journal {
        header,
        stamp,
        stage,
    })
}

fn retired_matches(actual: &Stamp, original: &Stamp) -> bool {
    let mut expected = original.clone();
    // rename updates ctime, but not the identity or contents of this inode.
    expected.ctime = actual.ctime;
    expected.ctime_nsec = actual.ctime_nsec;
    *actual == expected
}

fn inspect_recovery_files(
    anchors: &Anchors<'_>,
    profile: &ComputeProfile,
    journal: &Journal,
) -> Result<Installation> {
    let state = anchors.state.as_ref().ok_or(OsSetupError::NeedsRecovery)?;
    let names = state_names(state)?;
    let mut manifest = None;
    let mut retired = None;
    if names.len() != 2 || !names.iter().any(|name| name == PENDING) {
        return Err(OsSetupError::NeedsRecovery);
    }
    if names.iter().any(|name| name == MANIFEST) {
        let (record, stamp) = read_manifest(state, MANIFEST, anchors.paths.admin, profile)?;
        if stamp != journal.header.manifest || record.unit != journal.header.unit {
            return Err(OsSetupError::NeedsRecovery);
        }
        manifest = Some(stamp);
    } else if matches!(journal.stage, Some(Stage::RetireIntent | Stage::Retired))
        && names.iter().any(|name| name == RETIRED)
    {
        let (record, stamp) = read_manifest(state, RETIRED, anchors.paths.admin, profile)?;
        if !retired_matches(&stamp, &journal.header.manifest) || record.unit != journal.header.unit
        {
            return Err(OsSetupError::NeedsRecovery);
        }
        retired = Some(stamp);
    } else {
        return Err(OsSetupError::NeedsRecovery);
    }
    let unit = unit_stamp(anchors, profile)?;
    let unit_owned = unit.as_ref() == Some(&journal.header.unit);
    let consistent = match journal.stage {
        None | Some(Stage::StopSent | Stage::Stopped) => unit_owned,
        Some(Stage::UnlinkIntent) => unit_owned || unit.is_none(),
        Some(Stage::Retired) => unit.is_none() && retired.is_some(),
        _ => unit.is_none(),
    };
    if !consistent {
        return Err(OsSetupError::NeedsRecovery);
    }
    Ok(Installation {
        unit,
        state: Some(journal.header.state_dir.clone()),
        manifest,
        retired,
    })
}

fn inspect(
    anchors: &Anchors<'_>,
    profile: &ComputeProfile,
    recovery: bool,
    driver: &mut impl LocalServiceDriver,
) -> Result<(RemovalSnapshot, Option<Journal>)> {
    let journal = if recovery {
        Some(inspect_journal(anchors, profile)?)
    } else {
        None
    };
    let files = || match &journal {
        Some(journal) => inspect_recovery_files(anchors, profile, journal),
        None => observe_installation(anchors, profile),
    };
    let installation = files()?;
    let lookup_roots = anchors.shadows(&profile.unit)?;
    let os_release = debian_release(anchors)?;
    let executable = executable_stamp(anchors, "/usr/bin/systemctl")?;
    driver.systemd_available()?;
    let service = driver.observe_removal(&profile.unit)?;
    anchors.still_attached()?;
    if files()? != installation || anchors.shadows(&profile.unit)? != lookup_roots {
        return Err(OsSetupError::StalePlan);
    }
    match (installation.unit.is_some(), service) {
        (true, RemovalService::Active { uid, .. }) if uid == profile.uid => {}
        (true, RemovalService::Inactive) | (false, RemovalService::Missing) => {}
        (false, RemovalService::NeedsReload | RemovalService::Inactive) if recovery => {}
        _ => return Err(OsSetupError::Conflict),
    }
    let stamp = journal.as_ref().map(|journal| journal.stamp.clone());
    Ok((
        RemovalSnapshot {
            installation,
            lookup_roots,
            os_release,
            executable,
            service,
            journal: stamp,
        },
        journal,
    ))
}

fn actions(snapshot: &RemovalSnapshot, journal: Option<&Journal>) -> Result<Vec<UninstallAction>> {
    let service = snapshot.service;
    let unit_present = snapshot.installation.unit.is_some();
    let Some(journal) = journal else {
        return Ok(match service {
            RemovalService::Active { .. } => {
                vec![StopUnit, RemoveUnit, DaemonReload, RemoveManifest]
            }
            RemovalService::Inactive => vec![RemoveUnit, DaemonReload, RemoveManifest],
            _ => Vec::new(),
        });
    };
    match journal.stage {
        None => match (journal.header.stop, service) {
            (true, RemovalService::Active { .. }) => {
                Ok(vec![StopUnit, RemoveUnit, DaemonReload, RemoveManifest])
            }
            (_, RemovalService::Inactive) => Ok(vec![RemoveUnit, DaemonReload, RemoveManifest]),
            _ => Err(OsSetupError::NeedsRecovery),
        },
        Some(Stage::StopSent | Stage::Stopped | Stage::UnlinkIntent) if unit_present => {
            if service == RemovalService::Inactive {
                Ok(vec![RemoveUnit, DaemonReload, RemoveManifest])
            } else {
                Err(OsSetupError::NeedsRecovery)
            }
        }
        Some(Stage::UnlinkIntent | Stage::Unlinked) => Ok(vec![DaemonReload, RemoveManifest]),
        // A missing unit alone cannot prove that a manager-wide reload request
        // was processed. Require durable acknowledgement; never re-dispatch it.
        Some(Stage::ReloadSent) => Err(OsSetupError::NeedsRecovery),
        Some(Stage::Reloaded | Stage::RetireIntent | Stage::Retired)
            if service == RemovalService::Missing =>
        {
            if snapshot.installation.retired.is_some() {
                Ok(Vec::new())
            } else {
                Ok(vec![RemoveManifest])
            }
        }
        _ => Err(OsSetupError::NeedsRecovery),
    }
}

pub(in crate::os_setup) fn uninstall_plan(
    profile: ComputeProfile,
    recovery: bool,
    driver: &mut impl LocalServiceDriver,
    paths: &Paths,
) -> Result<UninstallPlan> {
    let anchors = Anchors::open(paths)?;
    let (snapshot, journal) = inspect(&anchors, &profile, recovery, driver).map_err(|error| {
        if recovery {
            OsSetupError::NeedsRecovery
        } else {
            error
        }
    })?;
    let (actions, recovery_blocked) = match actions(&snapshot, journal.as_ref()) {
        Ok(actions) => (actions, false),
        Err(OsSetupError::NeedsRecovery) if recovery => (Vec::new(), true),
        Err(error) => return Err(error),
    };
    let digest = hash(&encode(&(
        "dutkit-compute-uninstall-v1",
        recovery,
        &profile,
        &snapshot,
        &actions,
    ))?);
    let review = UninstallReview {
        scope: "local_compute_lan_os_uninstall",
        application_available: !recovery_blocked,
        owned: snapshot.installation.unit.is_some(),
        unit: format!("{UNIT_ROOT}/{}", profile.unit.as_str()),
        manifest: format!("{STATE_ROOT}/{MANIFEST}"),
        service: match snapshot.service {
            RemovalService::Active { uid, .. } => serde_json::json!(ServiceObservation::Loaded {
                active: ActiveState::Active,
                main_uid: Some(uid),
            }),
            RemovalService::Inactive => serde_json::json!(ServiceObservation::Loaded {
                active: ActiveState::Inactive,
                main_uid: None,
            }),
            RemovalService::Missing => serde_json::json!(ServiceObservation::Missing),
            RemovalService::NeedsReload => serde_json::json!(RemovalService::NeedsReload),
        },
        actions,
        recovery,
        journal_checkpoint: journal
            .as_ref()
            .and_then(|journal| journal.stage)
            .map(|stage| serde_json::json!(stage)),
        recovery_blocked,
        finalize_journal: recovery && !recovery_blocked,
        plan_digest: digest,
    };
    Ok(UninstallPlan {
        review,
        profile,
        snapshot,
    })
}

fn record(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = encode(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn append(state: &File, file: &mut File, owner: u32, stage: Stage) -> Result<()> {
    pending_binding(state, file, owner)?;
    io(file.write_all(&record(&stage)?))?;
    io(file.sync_all())
}

fn open_append(state: &File, owner: u32, journal: &Journal) -> Result<File> {
    let (pinned, observed) = pin_regular(state, PENDING, owner, Some(0o600), JOURNAL_LIMIT)?;
    let mut expected = journal.stamp.clone();
    expected.sha256 = None;
    if observed != expected {
        return Err(OsSetupError::NeedsRecovery);
    }
    let fd = io(fs::open(
        format!("/proc/self/fd/{}", pinned.as_raw_fd()),
        OFlags::WRONLY | OFlags::APPEND | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ))?;
    let file = File::from(fd);
    if Stamp::of(&file, None)? != expected {
        return Err(OsSetupError::NeedsRecovery);
    }
    Ok(file)
}

pub(in crate::os_setup) fn uninstall_apply(
    plan: &UninstallPlan,
    driver: &mut impl LocalServiceDriver,
    paths: &Paths,
) -> Result<()> {
    let anchors = Anchors::open(paths)?;
    let (snapshot, journal) = inspect(&anchors, &plan.profile, plan.review.recovery, driver)
        .map_err(|error| {
            if error == OsSetupError::NeedsRecovery {
                error
            } else {
                OsSetupError::StalePlan
            }
        })?;
    if snapshot != plan.snapshot {
        return Err(OsSetupError::StalePlan);
    }
    if !plan.review.recovery && plan.review.actions.is_empty() {
        return Ok(());
    }
    execute(&anchors, plan, driver, journal).map_err(|_| OsSetupError::NeedsRecovery)
}

fn execute(
    anchors: &Anchors<'_>,
    plan: &UninstallPlan,
    driver: &mut impl LocalServiceDriver,
    journal: Option<Journal>,
) -> Result<()> {
    let owner = anchors.paths.admin;
    let state = anchors.state.as_ref().ok_or(OsSetupError::NeedsRecovery)?;
    let profile = &plan.profile;
    let mut file = if let Some(journal) = journal {
        open_append(state, owner, &journal)?
    } else {
        let header = Header {
            uninstall_schema: 1,
            profile_hash: hash(&encode(profile)?),
            unit_dir: Stamp::of(&anchors.units, None)?,
            state_dir: Stamp::of(state, None)?,
            unit: plan
                .snapshot
                .installation
                .unit
                .clone()
                .ok_or(OsSetupError::NeedsRecovery)?,
            manifest: plan
                .snapshot
                .installation
                .manifest
                .clone()
                .ok_or(OsSetupError::NeedsRecovery)?,
            stop: plan.review.actions.contains(&StopUnit),
        };
        create(state, PENDING, &record(&header)?, 0o600)?
    };
    loop {
        pending_binding(state, &file, owner)?;
        let (snapshot, journal) = inspect(anchors, profile, true, driver)?;
        let journal = journal.ok_or(OsSetupError::NeedsRecovery)?;
        let remaining = actions(&snapshot, Some(&journal))?;
        if snapshot.executable != plan.snapshot.executable
            || snapshot.os_release != plan.snapshot.os_release
        {
            return Err(OsSetupError::NeedsRecovery);
        }
        let next = match journal.stage {
            None if journal.header.stop => {
                // There must be a stop record even if it is now inactive. In
                // that case record intent and observed completion without dispatch.
                if remaining.contains(&StopUnit) && !plan.review.actions.contains(&StopUnit) {
                    return Err(OsSetupError::NeedsRecovery);
                }
                if remaining.contains(&StopUnit) && snapshot.service != plan.snapshot.service {
                    return Err(OsSetupError::NeedsRecovery);
                }
                append(state, &mut file, owner, Stage::StopSent)?;
                if remaining.contains(&StopUnit) {
                    driver.effect(ServiceEffect::Stop, &profile.unit)?;
                }
                continue;
            }
            None | Some(Stage::StopSent) => Stage::Stopped,
            Some(Stage::Stopped) => Stage::UnlinkIntent,
            Some(Stage::UnlinkIntent) => {
                if snapshot.installation.unit.is_some() {
                    if unit_stamp(anchors, profile)?.as_ref() != Some(&journal.header.unit) {
                        return Err(OsSetupError::NeedsRecovery);
                    }
                    io(fs::unlinkat(
                        &anchors.units,
                        profile.unit.as_str(),
                        AtFlags::empty(),
                    ))?;
                }
                io(anchors.units.sync_all())?;
                Stage::Unlinked
            }
            Some(Stage::Unlinked) => {
                append(state, &mut file, owner, Stage::ReloadSent)?;
                driver.effect(ServiceEffect::DaemonReload, &profile.unit)?;
                if driver.observe_removal(&profile.unit)? != RemovalService::Missing {
                    return Err(OsSetupError::NeedsRecovery);
                }
                Stage::Reloaded
            }
            Some(Stage::ReloadSent) => return Err(OsSetupError::NeedsRecovery),
            Some(Stage::Reloaded) => Stage::RetireIntent,
            Some(Stage::RetireIntent) => {
                if snapshot.installation.manifest.is_some() {
                    let (_, stamp) = read_manifest(state, MANIFEST, owner, profile)?;
                    if stamp != journal.header.manifest {
                        return Err(OsSetupError::NeedsRecovery);
                    }
                    io(fs::renameat_with(
                        state,
                        MANIFEST,
                        state,
                        RETIRED,
                        RenameFlags::NOREPLACE,
                    ))?;
                }
                io(state.sync_all())?;
                Stage::Retired
            }
            Some(Stage::Retired) => {
                pending_binding(state, &file, owner)?;
                io(fs::unlinkat(state, PENDING, AtFlags::empty()))?;
                return io(state.sync_all());
            }
        };
        append(state, &mut file, owner, next)?;
    }
}
