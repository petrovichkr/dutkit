//! Trusted-local, fixed-path Debian 13 compute transport installation.
//!
//! Not a transport API, provisioning engine or upgrade executor.
//! Inputs are constructed from a validated topology, never deserialized plans.
use crate::topology::{ReviewablePlan, Role, RouteMode, Topology};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;

#[cfg(target_os = "linux")]
mod platform;

pub const STATE_ROOT: &str = "/var/lib/dutkit-os-setup";
pub const UNIT_ROOT: &str = "/etc/systemd/system";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsSetupError {
    UnsupportedProfile,
    LocalRootRequired,
    Preconditions,
    Conflict,
    NeedsRecovery,
    StalePlan,
    Declined,
    Unsupported,
}
impl fmt::Display for OsSetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnsupportedProfile => {
                "OS setup supports only compute-only LAN with one generated SSH unit"
            }
            Self::LocalRootRequired => "OS setup requires local root",
            Self::Preconditions => "OS setup local prerequisites are unavailable or unsafe",
            Self::Conflict => "OS setup conflict; foreign or edited state was preserved",
            Self::NeedsRecovery => {
                "OS setup requires manual reconciliation; do not repeat service commands"
            }
            Self::StalePlan => "OS setup observation changed after review; nothing applied",
            Self::Declined => "OS setup approval declined; nothing applied",
            Self::Unsupported => "OS setup requires Linux",
        })
    }
}
impl std::error::Error for OsSetupError {}
type Result<T> = std::result::Result<T, OsSetupError>;

/// Cannot be constructed from a string supplied to a service executor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnitName(String);
impl UnitName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Serialize)]
pub struct ComputeProfile {
    host: String,
    user: String,
    uid: u32,
    unit: UnitName,
    contents: String,
    key: String,
    known_hosts: String,
}

impl ComputeProfile {
    /// Pure eligibility check. Must precede all OS probes.
    pub fn from_topology(topology: &Topology, selected: &str) -> Result<Self> {
        let plan = ReviewablePlan::for_host(topology, selected)
            .map_err(|_| OsSetupError::UnsupportedProfile)?;
        let host = topology
            .hosts()
            .iter()
            .find(|host| host.id.as_str() == selected)
            .ok_or(OsSetupError::UnsupportedProfile)?;
        let mut steps = plan.ssh_steps();
        let step = steps.next().ok_or(OsSetupError::UnsupportedProfile)?;
        if host.roles != [Role::Compute]
            || host.uid == 0
            || host.uid == u32::MAX
            || host.user == "root"
            || plan.routes.len() != 1
            || plan.routes[0].mode != RouteMode::Lan
            || plan.routes[0].compute != host.id
            || plan.routes[0].gateway == host.id
            || plan.routes[0].workstation == host.id
            || plan.routes[0].bastion.is_some()
            || step.interactive
            || step.jump.is_some()
            || steps.next().is_some()
            || plan.files.len() != 1
            || plan.required_packages != ["openssh-client", "openssh-server", "tmux", "systemd"]
        {
            return Err(OsSetupError::UnsupportedProfile);
        }
        let name = plan.files[0]
            .path
            .strip_prefix("systemd/")
            .ok_or(OsSetupError::UnsupportedProfile)?;
        if !valid_unit(name) {
            return Err(OsSetupError::UnsupportedProfile);
        }
        Ok(Self {
            host: selected.to_owned(),
            user: host.user.clone(),
            uid: host.uid,
            unit: UnitName(name.to_owned()),
            contents: plan.files[0].contents.clone(),
            key: step.access.key_file.clone(),
            known_hosts: step.access.known_hosts_file.clone(),
        })
    }

    pub fn unit(&self) -> &UnitName {
        &self.unit
    }
}

fn valid_unit(name: &str) -> bool {
    name.len() <= 240
        && name.starts_with("dutkit-")
        && name.strip_suffix(".service").is_some_and(|stem| {
            stem.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequiredPackage {
    OpensshClient,
    OpensshServer,
    Tmux,
    Systemd,
}
impl RequiredPackage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpensshClient => "openssh-client",
            Self::OpensshServer => "openssh-server",
            Self::Tmux => "tmux",
            Self::Systemd => "systemd",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActiveState {
    Inactive,
    Active,
}

/// Strictly classified manager state; arbitrary properties are not plan input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ServiceObservation {
    Missing,
    Loaded {
        active: ActiveState,
        main_uid: Option<u32>,
    },
}

/// Only permitted service mutations. No shell, enable, restart or retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceEffect {
    DaemonReload,
    Start,
    Stop,
}

/// Trusted local CLI seam, deliberately separate from runtime/authentication.
/// Implementations must bound reads to 64 KiB / 2s and effects to 5s, classify
/// unsuccessful/uncertain dispatch as an error, and never retry effects.
pub trait LocalServiceDriver {
    fn systemd_available(&mut self) -> Result<()>;
    fn package_installed(&mut self, package: RequiredPackage) -> Result<()>;
    /// Loaded means exact UNIT_ROOT fragment, no drop-ins, disabled unit-file
    /// state, no transient/alias/mask, and only active/running or inactive/dead.
    fn observe(&mut self, unit: &UnitName) -> Result<ServiceObservation>;
    fn effect(&mut self, effect: ServiceEffect, unit: &UnitName) -> Result<()>;
    /// Strict removal-specific snapshot: no conflicting jobs or stop
    /// propagation; inactive/missing means no processes in the unit cgroup.
    fn observe_removal(&mut self, _unit: &UnitName) -> Result<RemovalService> {
        Err(OsSetupError::Unsupported)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RemovalService {
    Missing,
    Inactive,
    Active { pid: u32, uid: u32 },
    NeedsReload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OsAction {
    InstallUnit,
    DaemonReload,
    Start,
}

/// Immutable in-memory snapshot, not deserializable or an approval capability.
pub struct OsPlan {
    profile: ComputeProfile,
    start: bool,
    actions: Vec<OsAction>,
    digest: String,
    #[cfg(target_os = "linux")]
    snapshot: platform::Snapshot,
}
impl OsPlan {
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn actions(&self) -> &[OsAction] {
        &self.actions
    }
    /// Metadata only: no key contents, account names, endpoints or key paths.
    pub fn review(&self) -> serde_json::Value {
        serde_json::json!({
            "scope": "local_compute_lan_os_setup", "eligible": true,
            "application_available": true, "applied": false, "schema": 1,
            "unit": self.profile.unit.as_str(), "unit_root": UNIT_ROOT,
            "state_root": STATE_ROOT, "unit_sha256": hash(self.profile.contents.as_bytes()),
            "plan_digest": self.digest, "actions": self.actions, "start_requested": self.start,
            "noop": self.actions.is_empty(), "enable_on_boot": false,
            "prerequisites_verified": true, "api_mcp_hardware_health_verified": false,
        })
    }
}

/// Local exact-plan attestation, never serializable or remotely constructible.
pub struct OsApproval {
    digest: String,
}
impl OsApproval {
    pub fn for_plan(plan: &OsPlan) -> Self {
        Self {
            digest: plan.digest.clone(),
        }
    }
}

pub fn require_local_root() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        if !rustix::process::geteuid().is_root() || !rustix::process::getuid().is_root() {
            return Err(OsSetupError::LocalRootRequired);
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    Err(OsSetupError::Unsupported)
}

pub fn plan(
    profile: ComputeProfile,
    start: bool,
    driver: &mut impl LocalServiceDriver,
) -> Result<OsPlan> {
    require_local_root()?;
    #[cfg(target_os = "linux")]
    {
        platform::plan(profile, start, driver, &platform::Paths::fixed())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (profile, start, driver);
        Err(OsSetupError::Unsupported)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UninstallAction {
    StopUnit,
    RemoveUnit,
    DaemonReload,
    RemoveManifest,
}

/// Public metadata, separate from the authorization-bearing in-memory plan.
#[derive(Serialize)]
pub struct UninstallReview {
    scope: &'static str,
    application_available: bool,
    owned: bool,
    unit: String,
    manifest: String,
    service: serde_json::Value,
    actions: Vec<UninstallAction>,
    recovery: bool,
    journal_checkpoint: Option<serde_json::Value>,
    recovery_blocked: bool,
    finalize_journal: bool,
    plan_digest: String,
}

pub struct UninstallPlan {
    review: UninstallReview,
    #[cfg(target_os = "linux")]
    profile: ComputeProfile,
    #[cfg(target_os = "linux")]
    snapshot: platform::RemovalSnapshot,
}

impl UninstallPlan {
    pub fn review(&self) -> &UninstallReview {
        &self.review
    }

    pub fn digest(&self) -> &str {
        &self.review.plan_digest
    }

    pub fn can_apply(&self) -> bool {
        self.review.application_available
    }
}

impl OsApproval {
    pub fn for_uninstall(plan: &UninstallPlan) -> Self {
        Self {
            digest: plan.digest().to_owned(),
        }
    }
}

pub fn uninstall_plan(
    profile: ComputeProfile,
    recovery: bool,
    driver: &mut impl LocalServiceDriver,
) -> Result<UninstallPlan> {
    require_local_root()?;
    #[cfg(target_os = "linux")]
    {
        platform::uninstall_plan(profile, recovery, driver, &platform::Paths::fixed())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (profile, recovery, driver);
        Err(OsSetupError::Unsupported)
    }
}

pub fn uninstall_apply(
    plan: &UninstallPlan,
    approval: Option<OsApproval>,
    driver: &mut impl LocalServiceDriver,
) -> Result<()> {
    if approval.is_none_or(|approval| approval.digest != plan.digest()) {
        return Err(OsSetupError::Declined);
    }
    if !plan.can_apply() {
        return Err(OsSetupError::NeedsRecovery);
    }
    require_local_root()?;
    #[cfg(target_os = "linux")]
    {
        platform::uninstall_apply(plan, driver, &platform::Paths::fixed())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = driver;
        Err(OsSetupError::Unsupported)
    }
}

pub fn apply(
    plan: &OsPlan,
    approval: Option<OsApproval>,
    driver: &mut impl LocalServiceDriver,
) -> Result<()> {
    if approval.is_none_or(|approval| approval.digest != plan.digest) {
        return Err(OsSetupError::Declined);
    }
    require_local_root()?;
    #[cfg(target_os = "linux")]
    {
        platform::apply(plan, driver, &platform::Paths::fixed())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = driver;
        Err(OsSetupError::Unsupported)
    }
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| OsSetupError::Preconditions)
}
