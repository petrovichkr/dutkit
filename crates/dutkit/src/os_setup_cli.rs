//! Explicitly local OS setup. Never used by HTTP/MCP or runtime workers.
use super::{SetupArgs, UninstallArgs};
use dutkit_core::{
    os_setup::{self, ComputeProfile, OsApproval, OsSetupError},
    protected_file::read_private_file,
    topology::{ReviewablePlan, Topology},
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, IsTerminal, Read, Write},
    path::Path,
};

#[cfg(target_os = "linux")]
#[path = "os_setup_cli/process_driver.rs"]
mod process_driver;

fn error_value(error: OsSetupError) -> Value {
    let code = match error {
        OsSetupError::LocalRootRequired => "LOCAL_ROOT_REQUIRED",
        OsSetupError::UnsupportedProfile
        | OsSetupError::Preconditions
        | OsSetupError::Unsupported => "INVALID_ARGUMENT",
        OsSetupError::Conflict => "CONFLICT",
        OsSetupError::NeedsRecovery => "NEEDS_RECOVERY",
        OsSetupError::StalePlan => "STALE_PLAN",
        OsSetupError::Declined => "DECLINED",
    };
    json!({"ok": false, "error": {"code": code, "message": error.to_string(), "retryable": false}})
}

fn read_topology(path: &Path) -> Result<Topology, Value> {
    let bytes =
        read_private_file(path, 1_048_576).map_err(|_| error_value(OsSetupError::Preconditions))?;
    let text = std::str::from_utf8(&bytes).map_err(|_| error_value(OsSetupError::Preconditions))?;
    Topology::parse(text).map_err(|_| error_value(OsSetupError::UnsupportedProfile))
}

fn require_terminal(apply: bool) -> Result<(), Value> {
    if apply && (!std::io::stdin().is_terminal() || !std::io::stderr().is_terminal()) {
        return Err(json!({"ok": false, "error": {
            "code": "INTERACTIVE_REQUIRED",
            "message": "OS apply requires stdin and stderr TTYs and the exact displayed digest",
            "retryable": false,
        }}));
    }
    Ok(())
}

fn execute(args: &SetupArgs) -> Result<Value, Value> {
    os_setup::require_local_root().map_err(error_value)?;
    require_terminal(args.apply)?;
    let topology = read_topology(&args.topology)?;
    // Pure eligibility always precedes creation of any local observer.
    let profile = ComputeProfile::from_topology(&topology, &args.host).map_err(error_value)?;
    let offline = ReviewablePlan::for_host(&topology, &args.host)
        .map_err(|_| error_value(OsSetupError::UnsupportedProfile))?;
    #[cfg(target_os = "linux")]
    {
        let mut driver = process_driver::ProcessDriver;
        let plan = os_setup::plan(profile, args.start, &mut driver).map_err(error_value)?;
        let mut data =
            serde_json::to_value(&offline).map_err(|_| error_value(OsSetupError::Preconditions))?;
        data["os_setup"] = plan.review();
        let mut value = json!({"ok": true, "data": data});
        if args.apply {
            confirm(&plan.review(), plan.digest())?;
            // Same immutable plan, not a reconstruction. All FDs and the kernel
            // lock remain on this blocking worker through dispatch and commit.
            os_setup::apply(&plan, Some(OsApproval::for_plan(&plan)), &mut driver)
                .map_err(error_value)?;
            value["data"]["os_setup"]["applied"] = json!(true);
        }
        Ok(value)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (profile, offline);
        Err(error_value(OsSetupError::Unsupported))
    }
}

fn exact_approval(answer: &[u8], digest: &str) -> bool {
    answer.len() == 65 && answer[64] == b'\n' && &answer[..64] == digest.as_bytes()
}

#[cfg(target_os = "linux")]
pub(crate) fn confirm(review: &impl serde::Serialize, digest: &str) -> Result<(), Value> {
    let declined = || error_value(OsSetupError::Declined);
    {
        let mut tty = std::io::stderr().lock();
        let review = serde_json::to_string(review).map_err(|_| declined())?;
        writeln!(tty, "{review}").map_err(|_| declined())?;
        writeln!(
            tty,
            "Type the exact 64-character plan_digest to approve, or anything else to reject:"
        )
        .and_then(|()| tty.flush())
        .map_err(|_| declined())?;
    }
    let mut answer = Vec::new();
    std::io::stdin()
        .lock()
        .take(66)
        .read_until(b'\n', &mut answer)
        .map_err(|_| declined())?;
    if !exact_approval(&answer, digest) {
        return Err(declined());
    }
    Ok(())
}

pub async fn run(args: &SetupArgs, output_json: bool) -> u8 {
    let args = SetupArgs {
        topology: args.topology.clone(),
        host: args.host.clone(),
        plan: args.plan,
        apply: args.apply,
        local: args.local,
        start: args.start,
    };
    let result = tokio::task::spawn_blocking(move || execute(&args)).await;
    emit(result, output_json)
}

pub async fn uninstall(args: &UninstallArgs, output_json: bool) -> u8 {
    let plan = args.plan;
    let apply = args.apply;
    let recover = args.recover;
    let path = args.topology.clone();
    let host = args.host.clone();
    let result = tokio::task::spawn_blocking(move || {
        if plan == apply {
            return Err(json!({"ok": false, "error": {
                "code": "INVALID_ARGUMENT", "message": "uninstall requires --plan or --apply", "retryable": false
            }}));
        }
        os_setup::require_local_root().map_err(error_value)?;
        require_terminal(apply)?;
        let topology = read_topology(&path)?;
        let profile = ComputeProfile::from_topology(&topology, &host).map_err(error_value)?;
        #[cfg(target_os = "linux")]
        {
            let mut driver = process_driver::ProcessDriver;
            let plan = os_setup::uninstall_plan(profile, recover, &mut driver)
                .map_err(error_value)?;
            let mut value = json!({"ok": true, "data": plan.review()});
            if apply {
                if !plan.can_apply() {
                    return Err(error_value(OsSetupError::NeedsRecovery));
                }
                confirm(plan.review(), plan.digest())?;
                os_setup::uninstall_apply(&plan, Some(OsApproval::for_uninstall(&plan)), &mut driver)
                    .map_err(error_value)?;
                value["data"]["applied"] = json!(true);
            }
            Ok(value)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (profile, recover);
            Err(error_value(OsSetupError::Unsupported))
        }
    })
    .await;
    emit(result, output_json)
}

fn emit(result: Result<Result<Value, Value>, tokio::task::JoinError>, output_json: bool) -> u8 {
    let value = match result {
        Ok(Ok(value)) => value,
        Ok(Err(value)) => value,
        // A panic after dispatch cannot justify automatic retry or rollback.
        Err(_) => error_value(OsSetupError::NeedsRecovery),
    };
    let code = if value["ok"] == true {
        0
    } else {
        match value["error"]["code"].as_str() {
            Some("DECLINED") => 7,
            Some("CONFLICT" | "STALE_PLAN" | "NEEDS_RECOVERY") => 4,
            _ => 2,
        }
    };
    let encoded = if output_json {
        serde_json::to_string(&value)
    } else {
        serde_json::to_string_pretty(&value)
    };
    let Ok(encoded) = encoded else {
        return 1;
    };
    // Completion-output failure does not roll back or replay completed effects.
    if writeln!(std::io::stdout().lock(), "{encoded}").is_err() {
        return 1;
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_exact_digest_rejects_eof_suffix_crlf_and_wrong_digest() {
        let digest = "a".repeat(64);
        assert!(exact_approval(format!("{digest}\n").as_bytes(), &digest));
        for answer in [
            "".into(),
            digest.clone(),
            format!("{digest}\r\n"),
            format!("{digest}x\n"),
            format!("{}\n", "b".repeat(64)),
        ] {
            assert!(!exact_approval(answer.as_bytes(), &digest));
        }
    }
}
