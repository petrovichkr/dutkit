//! Explicit offline authenticity review. No installation, execution or DB access.
use clap::Args;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Debug, Args)]
pub struct UpgradeArgs {
    /// Required: only a read-only review is implemented, never installation.
    #[arg(long, required = true)]
    pub plan: bool,
    /// Existing private directory containing the signed manifest and two binaries.
    #[arg(long)]
    pub bundle_dir: PathBuf,
    /// Protected local public-key pin outside the bundle; no trust-on-first-use.
    #[arg(long)]
    pub trusted_key_file: PathBuf,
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
    if !args.plan {
        emit(
            json!({"ok":false,"error":{
                "code":"INVALID_ARGUMENT", "retryable":false,
                "message":"upgrade requires --plan; installing releases is not implemented"
            }}),
            output_json,
        );
        return 2;
    }
    let root = args.bundle_dir.clone();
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
