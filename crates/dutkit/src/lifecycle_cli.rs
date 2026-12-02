//! Local drafts, offline review, narrow OS setup and opt-in read-only diagnostics.
#[path = "local_doctor.rs"]
pub mod local_doctor;
#[path = "os_setup_cli.rs"]
pub mod os_setup_cli;
use clap::{ArgGroup, Args};
use dutkit_core::{
    protected_file::read_private_file,
    topology::{ReviewablePlan, Topology},
};
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};

const MAX_BYTES: usize = 1_048_576;
const INPUT_ERROR: &str =
    "topology unavailable, unsafe or invalid; use a protected regular TOML file";

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("setup_mode").required(true).multiple(false).args(["plan", "apply"])))]
pub struct SetupArgs {
    #[arg(long)]
    pub topology: PathBuf,
    #[arg(long)]
    pub host: String,
    /// Offline review by default; --local explicitly opts into OS observations.
    #[arg(long)]
    pub plan: bool,
    /// Fixed-path compute-only LAN setup; requires local root and exact TTY approval.
    #[arg(long)]
    pub apply: bool,
    /// Observe THIS machine's OS prerequisites; never a remote probe.
    #[arg(long)]
    pub local: bool,
    /// Explicitly start an inactive owned unit; requires --apply or --plan --local.
    #[arg(long)]
    pub start: bool,
}

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("uninstall_mode").required(true).multiple(false).args(["plan", "apply"])))]
pub struct UninstallArgs {
    #[arg(long)]
    pub topology: PathBuf,
    #[arg(long)]
    pub host: String,
    /// Inspect local ownership and proposed removal; never execute removal.
    #[arg(long)]
    pub plan: bool,
    /// Remove one owned unit after exact local TTY approval.
    #[arg(long)]
    pub apply: bool,
    /// Review or explicitly finish an interrupted uninstall.
    #[arg(long)]
    pub recover: bool,
}

#[derive(Debug, Args)]
pub struct InitArgs {
    /// Exclusively create a private local draft; never overwrite existing files.
    #[arg(long)]
    pub topology: PathBuf,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    #[arg(long)]
    pub topology: PathBuf,
    #[arg(long)]
    pub host: String,
    /// Also check the explicitly selected --endpoint using protected credentials.
    /// Never infer a remote endpoint from topology or probe SSH/devices/services.
    #[arg(long)]
    pub gateway: bool,
    /// Read-only OS, package, version and generated-unit checks on THIS machine.
    /// Does not contact the selected host, SSH endpoints or hardware.
    #[arg(long)]
    pub local: bool,
}

/// Protected read and pure plan construction, also usable by embedding callers.
pub fn load_plan(path: &Path, host: &str) -> Result<ReviewablePlan, &'static str> {
    let bytes = read_private_file(path, MAX_BYTES).map_err(|_| INPUT_ERROR)?;
    let input = std::str::from_utf8(&bytes).map_err(|_| INPUT_ERROR)?;
    let topology = Topology::parse(input).map_err(|_| INPUT_ERROR)?;
    ReviewablePlan::for_host(&topology, host).map_err(|_| INPUT_ERROR)
}

pub async fn setup(args: &SetupArgs, output_json: bool) -> u8 {
    if args.plan == args.apply || (args.start && !args.apply && !args.local) {
        return failure(
            "setup requires exactly --plan or --apply; --start requires --apply or --plan --local",
            output_json,
        );
    }
    if args.apply || args.local {
        return os_setup_cli::run(args, output_json).await;
    }
    match load_plan(&args.topology, &args.host) {
        Ok(plan) => emit(&json!({"ok": true, "data": plan}), output_json),
        Err(error) => failure(error, output_json),
    }
}

pub async fn init(args: &InitArgs, output_json: bool) -> u8 {
    match create_draft(&args.topology) {
        Ok(()) => emit(
            &json!({"ok": true, "data": {"created": true, "draft": true, "services_changed": false}}),
            output_json,
        ),
        Err(error) => failure(error, output_json),
    }
}

#[derive(Debug, Serialize)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub status: &'static str,
    pub description: &'static str,
    pub required_role: &'static str,
    pub hint: &'static str,
}

/// Reports plan validation only. A successful result is not operational health.
pub fn doctor_checks() -> Vec<DoctorCheck> {
    vec![
        DoctorCheck {
            id: "topology_plan",
            status: "pass",
            description: "Protected TOML and selected-host review plan validated",
            required_role: "local_config_owner",
            hint: "Review the host-scoped plan; validation does not apply it",
        },
        DoctorCheck {
            id: "target_os",
            status: "skipped",
            description: "Debian 13 is the target; running OS not probed",
            required_role: "local_admin",
            hint: "Verify the target OS separately in an approved disposable environment",
        },
        DoctorCheck {
            id: "packages_services",
            status: "skipped",
            description: "Package availability and systemd service health not probed",
            required_role: "local_admin",
            hint: "Inspect the declared package checks; do not install or start services implicitly",
        },
        DoctorCheck {
            id: "ssh_keys_transport",
            status: "skipped",
            description: "SSH keys, host keys, network and forwarding policy not probed",
            required_role: "local_admin",
            hint: "Validate approved SSH paths and generated policy before separate transport acceptance",
        },
        DoctorCheck {
            id: "api_hardware",
            status: "skipped",
            description: "MCP/API authentication, leases and hardware not probed",
            required_role: "observer",
            hint: "Use explicit --gateway with protected credentials for read-only API/MCP checks; hardware remains separate",
        },
    ]
}

pub async fn doctor(args: &DoctorArgs, output_json: bool) -> u8 {
    match load_plan(&args.topology, &args.host) {
        Ok(plan) => {
            let mut checks = doctor_checks();
            if args.local {
                checks.retain(|check| !matches!(check.id, "target_os" | "packages_services"));
                checks.extend(local_doctor::checks(&plan).await);
            }
            emit(
                &json!({"ok": true, "data": {"scope": if args.local { "local_machine" } else { "plan_only" }, "operational_health_verified": false, "plan": plan, "checks": checks}}),
                output_json,
            )
        }
        Err(error) => failure(error, output_json),
    }
}

fn emit(value: &serde_json::Value, output_json: bool) -> u8 {
    use std::io::Write;
    let serialized = if output_json {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    };
    let Ok(serialized) = serialized else {
        return 1;
    };
    if writeln!(std::io::stdout().lock(), "{serialized}").is_err() {
        return 1;
    }
    0
}

fn failure(message: &'static str, output_json: bool) -> u8 {
    if output_json {
        let _ = emit(
            &json!({"ok": false, "error": {"code": "INVALID_ARGUMENT", "message": message, "retryable": false}}),
            true,
        );
    } else {
        eprintln!("dutkit: {message}");
    }
    2
}

/// Linux-only exclusive creation through pinned, non-symlink directory handles.
/// No other files are created; failure may leave only this new partial draft.
pub fn create_draft(path: &Path) -> Result<(), &'static str> {
    dutkit_core::topology::create_local_topology_draft(path)
        .map_err(|_| "draft not created: target exists or local path is unsafe or unavailable")
}
