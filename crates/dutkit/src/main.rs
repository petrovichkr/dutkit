use clap::{Parser, Subcommand, ValueEnum};
use dutkit_core::{config::Config, resources::DeviceCatalog};
use dutkit_protocol::ErrorCode;
use serde_json::json;
use std::{io::Read, path::PathBuf, process::ExitCode};

mod component_logs;
mod lifecycle_cli;
mod managed_cli;
mod network;
#[cfg(target_os = "linux")]
mod operator;
mod release_cli;

const MAX_CONFIG_BYTES: u64 = 1_048_576;

#[derive(Parser)]
#[command(
    version,
    about = "DutKit authenticated loopback HTTP client and local configuration validation",
    after_help = "Network commands require --token-file or DUTKIT_TOKEN_FILE (protected file pathname). UART logs are untrusted base64 binary mock data. UART test-exchange queues an explicitly enabled fixed mock profile with a required idempotency key. Linux operator reconciliation uses a local Unix socket and interactive confirmation. Init creates a local topology draft; setup --plan and doctor validate review-only plans, not installed services. Debug status reads explicit mock state only, not OpenOCD health; infrastructure execution is not implemented. No physical devices are opened by this client."
)]
struct Cli {
    #[arg(long, global = true, value_enum, default_value_t = Output::Text)]
    output: Output,
    #[arg(long, global = true, default_value = "http://127.0.0.1:8765")]
    endpoint: String,
    #[arg(long, global = true)]
    token_file: Option<PathBuf>,
    /// Total request deadline in seconds (1..=600). Requests are never replayed.
    #[arg(long, global = true, default_value = "30", value_parser = clap::value_parser!(u64).range(1..=600))]
    timeout: u64,
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, ValueEnum)]
enum Output {
    Text,
    Json,
}

#[derive(Subcommand)]
enum Command {
    /// Read bounded local transport journal metadata; never raw messages or services control.
    Logs(component_logs::LogsArgs),
    /// Verify a local Ed25519 bundle and review upgrade; never install or execute it.
    Upgrade(release_cli::UpgradeArgs),
    /// Read explicit mock debug state; never start services or access target memory.
    Debug {
        #[command(subcommand)]
        command: network::DebugCommand,
    },
    /// Inspect or plan changes in an explicit private managed-file root; no executor.
    Managed {
        #[command(subcommand)]
        command: managed_cli::ManagedCommand,
    },
    /// Exclusively create a private local topology draft; no services are changed.
    Init(lifecycle_cli::InitArgs),
    /// Review the selected host's Debian 13 plan; never install or execute it.
    Setup(lifecycle_cli::SetupArgs),
    /// Review or remove one product-owned compute LAN transport unit.
    Uninstall(lifecycle_cli::UninstallArgs),
    /// Validate a local topology plan; OS, packages and services remain unchecked.
    Doctor(lifecycle_cli::DoctorArgs),
    /// Query authenticated daemon health.
    Health,
    /// Check the approved endpoint's HTTP health and MCP compatibility; never write a client profile.
    Connect,
    /// Summarize authorized gateway/adapters; never infer host service or physical health.
    Status,
    Devices {
        #[command(subcommand)]
        command: network::DevicesCommand,
    },
    Lease {
        #[command(subcommand)]
        command: network::LeaseCommand,
    },
    /// Inspect the stand catalog.
    Stands {
        #[command(subcommand)]
        command: network::StandsCommand,
    },
    /// Manage a lease on a whole stand.
    Stand {
        #[command(subcommand)]
        command: network::StandCommand,
    },
    Jobs {
        #[command(subcommand)]
        command: network::JobsCommand,
    },
    Uart {
        #[command(subcommand)]
        command: network::UartCommand,
    },
    #[cfg(target_os = "linux")]
    Operator {
        #[command(subcommand)]
        command: operator::Command,
    },
    /// Validate local configuration without opening devices, SQLite or sockets.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    Validate {
        #[arg(long)]
        file: PathBuf,
    },
}

fn validate(path: &std::path::Path) -> Result<(usize, usize), &'static str> {
    // This local command accepts regular files only. No stdin, FIFO, device,
    // socket, symlink or implicit hardware discovery. The caller must control
    // the containing directory; this is not a hostile-directory sandbox.
    let metadata =
        std::fs::symlink_metadata(path).map_err(|_| "configuration file is not accessible")?;
    if !metadata.file_type().is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return Err("configuration must be a regular file of at most 1 MiB");
    }
    let file = std::fs::File::open(path).map_err(|_| "configuration file is not accessible")?;
    if !file
        .metadata()
        .map_err(|_| "configuration file is not accessible")?
        .is_file()
    {
        return Err("configuration must be a regular file");
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "configuration file could not be read")?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err("configuration exceeds 1 MiB");
    }
    let toml = std::str::from_utf8(&bytes).map_err(|_| "configuration must be UTF-8")?;
    let config = Config::parse(toml)
        .map_err(|_| "invalid configuration: check schema, fields, selectors and limits")?;
    let catalog = DeviceCatalog::from_config(&config);
    Ok((catalog.devices().len(), catalog.groups().len()))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error)
            if matches!(
                error.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            let _ = error.print();
            return ExitCode::SUCCESS;
        }
        Err(_) => {
            // Clap errors can echo arbitrary argv (including mistakenly supplied
            // secrets). Keep diagnostics static rather than displaying them.
            eprintln!("dutkit: invalid arguments; use --help");
            return ExitCode::from(2);
        }
    };
    #[cfg(target_os = "linux")]
    if let Command::Operator { command } = &cli.command {
        return ExitCode::from(operator::run(command, matches!(cli.output, Output::Json)).await);
    }
    let output_json = matches!(cli.output, Output::Json);
    match &cli.command {
        Command::Uninstall(args) => {
            return ExitCode::from(
                lifecycle_cli::os_setup_cli::uninstall(args, matches!(cli.output, Output::Json))
                    .await,
            );
        }
        Command::Logs(args) => {
            return ExitCode::from(
                component_logs::run(args, matches!(cli.output, Output::Json)).await,
            );
        }
        Command::Upgrade(args) => {
            return ExitCode::from(
                release_cli::run(args, matches!(cli.output, Output::Json)).await,
            );
        }
        Command::Managed { command } => {
            return ExitCode::from(managed_cli::run(command, output_json).await);
        }
        Command::Init(args) => return ExitCode::from(lifecycle_cli::init(args, output_json).await),
        Command::Setup(args) => {
            return ExitCode::from(lifecycle_cli::setup(args, output_json).await);
        }
        Command::Doctor(args) if !args.gateway => {
            return ExitCode::from(lifecycle_cli::doctor(args, output_json).await);
        }
        _ => {}
    }
    let Command::Config {
        command: ConfigCommand::Validate { file },
    } = &cli.command
    else {
        return ExitCode::from(network::run(&cli).await);
    };
    let request_id = format!("local-config-{}", std::process::id());
    match validate(file) {
        Ok((devices, groups)) => {
            match cli.output {
                Output::Text => println!(
                    "Configuration valid: {devices} devices, {groups} physical resource groups"
                ),
                Output::Json => println!(
                    "{}",
                    json!({"ok": true, "request_id": request_id, "data": {"valid": true, "devices": devices, "physical_resource_groups": groups}})
                ),
            }
            ExitCode::SUCCESS
        }
        Err(message) => {
            if matches!(cli.output, Output::Json) {
                println!(
                    "{}",
                    json!({"ok": false, "request_id": request_id, "error": {"code": ErrorCode::InvalidArgument, "message": message, "retryable": false}})
                );
            }
            eprintln!("dutkit: {message}");
            ExitCode::from(2)
        }
    }
}
