//! Offline authenticity review and explicit local mock release maintenance.
use clap::{ArgGroup, Args};
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Args)]
#[command(group(ArgGroup::new("mode").required(true).multiple(false).args(["plan", "apply", "serve"])))]
pub struct UpgradeArgs {
    /// Offline authenticity review, or read-only review of a selected local installation.
    #[arg(long, required = true)]
    pub plan: bool,
    /// Existing private directory containing the signed manifest and two binaries.
    #[arg(long)]
    pub bundle_dir: Option<PathBuf>,
    /// Protected local public-key pin outside the bundle; no trust-on-first-use.
    #[arg(long)]
    pub trusted_key_file: PathBuf,
    /// Exact-TTY-confirmed switch of the two installed binaries.
    #[arg(long, requires = "installation_dir")]
    pub apply: bool,
    /// Review or switch back to the installed previous pair.
    #[arg(long, requires = "installation_dir", conflicts_with_all = ["bundle_dir", "recover", "serve"])]
    pub rollback: bool,
    /// Review or finalize an interrupted switch without replay.
    #[arg(long, requires = "installation_dir", conflicts_with_all = ["bundle_dir", "backup_receipt", "serve"])]
    pub recover: bool,
    /// Run one guarded foreground mock daemon from the selected pair.
    #[arg(long, requires = "installation_dir", conflicts_with_all = ["bundle_dir", "backup_receipt"])]
    pub serve: bool,
    /// Existing protected two-release installation (no initial provisioning).
    #[arg(long)]
    pub installation_dir: Option<PathBuf>,
    /// Protected operator attestation of an offline backup for this maintenance window.
    #[arg(long, requires = "installation_dir")]
    pub backup_receipt: Option<PathBuf>,
}

fn emit(value: Value, output_json: bool) {
    if output_json {
        println!("{value}");
    } else {
        // All projected fields are bounded typed metadata, never input file text.
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
        );
    }
}

pub async fn run(args: &UpgradeArgs, output_json: bool) -> u8 {
    if let Some(installation) = &args.installation_dir {
        #[cfg(target_os = "linux")]
        return local(args, installation.clone(), output_json).await;
        #[cfg(not(target_os = "linux"))]
        let _ = installation;
    }
    let Some(root) = args
        .bundle_dir
        .clone()
        .filter(|_| args.plan && args.installation_dir.is_none())
    else {
        emit(
            json!({"ok":false,"error":{
                "code":"INVALID_ARGUMENT", "retryable":false,
                "message":"offline upgrade review requires --plan and a local bundle"
            }}),
            output_json,
        );
        return 2;
    };
    let key = args.trusted_key_file.clone();
    let result = tokio::task::spawn_blocking(move || {
        dutkit_core::release::plan_release(&root, &key, std::env::consts::ARCH)
    })
    .await;
    match result {
        Ok(Ok(review)) => {
            emit(json!({"ok":true,"data":review}), output_json);
            0
        }
        _ => {
            emit(
                json!({"ok":false,"error":{
                    "code":"INVALID_ARGUMENT", "retryable":false,
                    "message":"offline release review failed; require a protected compatible bundle and explicit public-key pin"
                }}),
                output_json,
            );
            2
        }
    }
}

#[cfg(target_os = "linux")]
fn local_error(error: dutkit_core::release::switching::SwitchError) -> Value {
    use dutkit_core::release::switching::SwitchError;
    let (code, message) = match error {
        SwitchError::Busy => ("BUSY", "the installation maintenance lock is held"),
        SwitchError::Conflict => (
            "CONFLICT",
            "the installed release or its prerequisites do not match",
        ),
        SwitchError::NeedsRecovery => (
            "NEEDS_RECOVERY",
            "release state needs reconciliation; no automatic replay",
        ),
        SwitchError::Stale => ("STALE_PLAN", "release plan changed after review"),
        SwitchError::Unsafe | SwitchError::Release(_) => (
            "INVALID_ARGUMENT",
            "unsafe or incompatible release installation or inputs",
        ),
    };
    json!({"ok":false,"error":{"code":code,"message":message,"retryable":false}})
}

#[cfg(target_os = "linux")]
async fn local(args: &UpgradeArgs, installation: PathBuf, output_json: bool) -> u8 {
    use dutkit_core::release::switching::{self, Operation};
    use std::io::IsTerminal;

    let pin = args.trusted_key_file.clone();
    if args.serve {
        return match serve(installation, pin).await {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("{}", local_error(error));
                4
            }
        };
    }
    if args.apply && (!std::io::stdin().is_terminal() || !std::io::stderr().is_terminal()) {
        emit(
            json!({"ok":false,"error":{"code":"INTERACTIVE_REQUIRED","message":"release apply requires exact TTY approval","retryable":false}}),
            output_json,
        );
        return 2;
    }
    let operation = if args.rollback {
        Operation::Rollback
    } else if args.recover {
        Operation::Recover
    } else {
        Operation::Upgrade
    };
    let bundle = args.bundle_dir.clone();
    let backup = args.backup_receipt.clone();
    let apply = args.apply;
    let result = tokio::task::spawn_blocking(move || {
        let request = switching::Request {
            installation: &installation,
            pin: &pin,
            bundle: bundle.as_deref(),
            backup_receipt: backup.as_deref(),
            operation,
        };
        let review = switching::plan(&request).map_err(local_error)?;
        let review = if apply {
            crate::lifecycle_cli::os_setup_cli::confirm(&review, &review.plan_digest)?;
            switching::apply(&request, &review.plan_digest).map_err(local_error)?
        } else {
            review
        };
        Ok(json!({"ok":true,"data":review,"applied":apply}))
    })
    .await;
    match result {
        Ok(Ok(value)) => {
            emit(value, output_json);
            0
        }
        other => {
            let value = match other {
                Ok(Err(value)) => value,
                _ => local_error(switching::SwitchError::NeedsRecovery),
            };
            let code = match value["error"]["code"].as_str() {
                Some("DECLINED") => 7,
                Some("INVALID_ARGUMENT") => 2,
                _ => 4,
            };
            emit(value, output_json);
            code
        }
    }
}

#[cfg(target_os = "linux")]
async fn serve(
    installation: PathBuf,
    pin: PathBuf,
) -> Result<(), dutkit_core::release::switching::SwitchError> {
    use dutkit_core::release::switching::{Launch, SwitchError};
    use rustix::process::{Pid, Signal, kill_process};
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).map_err(|_| SwitchError::Unsafe)?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| SwitchError::Unsafe)?;
    let launch = tokio::task::spawn_blocking(move || Launch::prepare(&installation, &pin))
        .await
        .map_err(|_| SwitchError::NeedsRecovery)??;
    let mut command = tokio::process::Command::from(launch.command()?);
    launch.inherit_lock()?;
    let child = command.spawn();
    launch.close_lock_on_exec()?;
    let mut child = child.map_err(|_| SwitchError::NeedsRecovery)?;
    let pid = child
        .id()
        .and_then(|id| Pid::from_raw(id as i32))
        .ok_or(SwitchError::NeedsRecovery)?;
    let (status, requested) = tokio::select! {
        status = child.wait() => (status, false),
        _ = term.recv() => {
            let _ = kill_process(pid, Signal::TERM);
            (child.wait().await, true)
        },
        _ = interrupt.recv() => {
            let _ = kill_process(pid, Signal::TERM);
            (child.wait().await, true)
        },
    };
    if !requested || !status.is_ok_and(|status| status.success()) {
        return Err(SwitchError::NeedsRecovery);
    }
    launch.mark_clean()
}
