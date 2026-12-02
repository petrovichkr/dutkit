//! Local private managed files only. No host service, package or binary executor.
use clap::{ArgGroup, Args, Subcommand};
use dutkit_core::{
    lifecycle::{self, LifecycleError, LocalApproval, ManagedPlan},
    protected_file::read_private_file,
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, IsTerminal, Read, Write},
    path::PathBuf,
};

const MAX_BUNDLE_BYTES: usize = 1_048_576;
const SCOPE: &str = "private_managed_files";

#[derive(Clone, Debug, Subcommand)]
pub enum ManagedCommand {
    /// Read private managed-file metadata/drift; never probe services or hardware.
    Inspect(RootArgs),
    /// Plan or interactively apply private managed-file setup, not OS installation.
    Setup(BundlePlanArgs),
    /// Plan/apply private config-file replacement, not a trusted binary release upgrade.
    Upgrade(BundlePlanArgs),
    /// Plan/apply restoration of the previous managed-file backup.
    Rollback(PlanArgs),
    /// Plan/apply removal of unchanged owned files, not user data or host services.
    Uninstall(PlanArgs),
    /// Plan/apply recovery of an interrupted local managed-file application.
    Recover(PlanArgs),
}

#[derive(Clone, Debug, Args)]
pub struct RootArgs {
    /// Existing current-UID private 0700 directory; never created or chmodded.
    #[arg(long)]
    pub root: PathBuf,
}

#[derive(Clone, Debug, Args)]
#[command(group(ArgGroup::new("managed_mode").required(true).multiple(false).args(["plan", "apply"])))]
pub struct PlanArgs {
    #[command(flatten)]
    pub target: RootArgs,
    /// Review metadata without changing any files.
    #[arg(long)]
    pub plan: bool,
    /// Apply private files only, requiring a TTY and the exact displayed digest.
    #[arg(long)]
    pub apply: bool,
}

#[derive(Clone, Debug, Args)]
pub struct BundlePlanArgs {
    #[command(flatten)]
    pub target: PlanArgs,
    /// Local protected 0600 regular TOML file; no links, URLs or downloads.
    #[arg(long)]
    pub bundle: PathBuf,
}

#[derive(Debug)]
pub struct ManagedCliError {
    pub code: &'static str,
    pub message: &'static str,
    pub exit_code: u8,
}

impl From<LifecycleError> for ManagedCliError {
    fn from(error: LifecycleError) -> Self {
        let (code, message, exit_code) = match error {
            LifecycleError::Conflict => (
                "CONFLICT",
                "managed-file conflict; foreign or edited files were preserved",
                4,
            ),
            LifecycleError::NeedsRecovery => (
                "NEEDS_RECOVERY",
                "root busy or managed-file recovery review required; do not retry automatically",
                4,
            ),
            LifecycleError::CorruptMetadata => (
                "INVALID_ARGUMENT",
                "managed-file metadata is invalid; nothing was applied",
                2,
            ),
            LifecycleError::UnsafeRoot => (
                "INVALID_ARGUMENT",
                "root unavailable or unsafe; require an existing private 0700 directory",
                2,
            ),
            LifecycleError::Unsupported => (
                "INVALID_ARGUMENT",
                "managed-file planning requires Linux and procfs",
                2,
            ),
            LifecycleError::InvalidInput => (
                "INVALID_ARGUMENT",
                "invalid managed-file bundle, paths, version or bounds",
                2,
            ),
            LifecycleError::StalePlan => (
                "STALE_PLAN",
                "reviewed filesystem state changed; plan was not applied",
                4,
            ),
            LifecycleError::Declined => (
                "DECLINED",
                "managed-file approval declined; no files changed",
                7,
            ),
            LifecycleError::Io => (
                "INVALID_ARGUMENT",
                "managed-file plan unavailable; nothing was applied",
                2,
            ),
        };
        Self {
            code,
            message,
            exit_code,
        }
    }
}

fn require_mode(args: &PlanArgs) -> Result<(), ManagedCliError> {
    if args.plan == args.apply {
        return Err(ManagedCliError {
            code: "INVALID_ARGUMENT",
            message: "managed files require exactly one of --plan or --apply",
            exit_code: 2,
        });
    }
    Ok(())
}

fn bundle_plan(args: &BundlePlanArgs, upgrade: bool) -> Result<ManagedPlan, ManagedCliError> {
    require_mode(&args.target)?;
    let bytes = read_private_file(&args.bundle, MAX_BUNDLE_BYTES).map_err(|_| ManagedCliError {
        code: "INVALID_ARGUMENT",
        message: "bundle unavailable or unsafe; require a current-UID 0600 regular local TOML file",
        exit_code: 2,
    })?;
    let (version, files) = lifecycle::parse_bundle(&bytes)?;
    let root = &args.target.target.root;
    Ok(if upgrade {
        lifecycle::plan_upgrade(root, files, &version)?
    } else {
        lifecycle::plan_setup(root, files, &version)?
    })
}

fn plan_value(operation: &str, plan: &ManagedPlan) -> Result<Value, ManagedCliError> {
    let root = plan.root().to_str().ok_or(ManagedCliError {
        code: "INVALID_ARGUMENT",
        message: "managed root must have an exact UTF-8 reviewable path",
        exit_code: 2,
    })?;
    let files: Vec<_> = plan
        .review()
        .into_iter()
        .map(|file| {
            let bytes_after = plan.contents_after(&file.path).map(<[u8]>::len);
            json!({
                "path": file.path, "before_sha256": file.before_sha256,
                "after_sha256": file.after_sha256, "bytes_after": bytes_after,
            })
        })
        .collect();
    Ok(json!({
        "ok": true, "data": {
            "scope": SCOPE, "operation": operation, "applied": false,
            "application_available": true, "root": root, "plan_digest": plan.digest(),
            "noop": plan.is_noop(), "file_count": files.len(), "files": files,
            "release_authenticity_verified": false,
        }
    }))
}

fn mode(command: &ManagedCommand) -> Option<&PlanArgs> {
    match command {
        ManagedCommand::Inspect(_) => None,
        ManagedCommand::Setup(args) | ManagedCommand::Upgrade(args) => Some(&args.target),
        ManagedCommand::Rollback(args)
        | ManagedCommand::Uninstall(args)
        | ManagedCommand::Recover(args) => Some(args),
    }
}

fn build_plan(command: &ManagedCommand) -> Result<(&'static str, ManagedPlan), ManagedCliError> {
    if let Some(args) = mode(command) {
        require_mode(args)?;
    }
    Ok(match command {
        ManagedCommand::Setup(args) => ("setup", bundle_plan(args, false)?),
        ManagedCommand::Upgrade(args) => ("upgrade", bundle_plan(args, true)?),
        ManagedCommand::Rollback(args) => {
            ("rollback", lifecycle::plan_rollback(&args.target.root)?)
        }
        ManagedCommand::Uninstall(args) => {
            ("uninstall", lifecycle::plan_uninstall(&args.target.root)?)
        }
        ManagedCommand::Recover(args) => ("recover", lifecycle::plan_recovery(&args.target.root)?),
        ManagedCommand::Inspect(_) => {
            return Err(ManagedCliError {
                code: "INVALID_ARGUMENT",
                message: "inspection does not have an application plan",
                exit_code: 2,
            });
        }
    })
}

/// Synchronous read-only construction for local embedding/tests. Async callers
/// must use `run` or their own blocking pool; no input contents enter the output.
pub fn review(command: &ManagedCommand) -> Result<Value, ManagedCliError> {
    if mode(command).is_some_and(|args| !args.plan || args.apply) {
        return Err(ManagedCliError {
            code: "INVALID_ARGUMENT",
            message: "read-only review requires --plan, not --apply",
            exit_code: 2,
        });
    }
    match command {
        ManagedCommand::Inspect(args) => {
            let status = lifecycle::inspect(&args.root)?;
            Ok(json!({"ok": true, "data": {
                "scope": SCOPE, "operation": "inspect", "applied": false,
                "application_available": true, "release_authenticity_verified": false,
                "status": {"version": status.version, "owned": status.owned,
                    "drift": status.drift, "needs_recovery": status.needs_recovery}
            }}))
        }
        _ => {
            let (operation, plan) = build_plan(command)?;
            plan_value(operation, &plan)
        }
    }
}

fn execute(command: &ManagedCommand) -> Result<Value, ManagedCliError> {
    let Some(args) = mode(command) else {
        return review(command);
    };
    require_mode(args)?;
    if !args.apply {
        return review(command);
    }
    // Check both terminal endpoints before reading the bundle or constructing a
    // plan. No --yes, argv digest, stdin pipe or output-mode flag grants approval.
    if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
        return Err(ManagedCliError {
            code: "INTERACTIVE_REQUIRED",
            message: "managed apply requires interactive confirmation on stdin and stderr TTYs",
            exit_code: 2,
        });
    }
    let (operation, plan) = build_plan(command)?;
    let mut value = plan_value(operation, &plan)?;
    let terminal_error = || ManagedCliError {
        code: "DECLINED",
        message: "managed-file approval unavailable or declined; no files changed",
        exit_code: 7,
    };
    {
        let mut terminal = std::io::stderr().lock();
        let metadata = serde_json::to_string(&value).map_err(|_| terminal_error())?;
        writeln!(terminal, "{metadata}").map_err(|_| terminal_error())?;
        writeln!(
            terminal,
            "Type the exact 64-character plan_digest to approve, or anything else to reject:"
        )
        .and_then(|()| terminal.flush())
        .map_err(|_| terminal_error())?;
    }
    let mut answer = Vec::new();
    std::io::stdin()
        .lock()
        .take(66)
        .read_until(b'\n', &mut answer)
        .map_err(|_| terminal_error())?;
    if answer.len() != 65 || answer[64] != b'\n' || &answer[..64] != plan.digest().as_bytes() {
        return Err(terminal_error());
    }
    // Apply this exact immutable in-memory plan, never reconstruct a new one
    // after approval. Core locks the root and rejects a changed snapshot.
    lifecycle::apply_plan(&plan, Some(LocalApproval::for_plan(&plan)))?;
    value["data"]["applied"] = json!(true);
    Ok(value)
}

fn emit(value: &Value, output_json: bool) -> Result<(), ()> {
    let serialized = if output_json {
        serde_json::to_string(value)
    } else {
        serde_json::to_string_pretty(value)
    }
    .map_err(|_| ())?;
    writeln!(std::io::stdout().lock(), "{serialized}").map_err(|_| ())
}

/// Parent dispatch: run(command, matches!(cli.output, Output::Json)).await.
/// All filesystem work, terminal reads and exact-plan application are blocking
/// pool work. No service/network/package/binary action exists.
pub async fn run(command: &ManagedCommand, output_json: bool) -> u8 {
    let command = command.clone();
    let result = tokio::task::spawn_blocking(move || execute(&command)).await;
    let result = result.unwrap_or(Err(ManagedCliError {
        code: "INTERNAL_ERROR",
        message: "managed-file worker failed; inspect before retrying",
        exit_code: 1,
    }));
    match result {
        Ok(value) => {
            if emit(&value, output_json).is_ok() {
                0
            } else {
                1
            }
        }
        Err(error) => {
            if output_json
                && emit(
                    &json!({"ok": false, "error": {
                        "code": error.code, "message": error.message, "retryable": false,
                    }}),
                    true,
                )
                .is_err()
            {
                return 1;
            }
            eprintln!("dutkit: {}", error.message);
            error.exit_code
        }
    }
}
