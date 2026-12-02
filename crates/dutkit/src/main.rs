use clap::{Parser, Subcommand, ValueEnum};
use dutkit_core::{config::Config, resources::DeviceCatalog};
use dutkit_protocol::ErrorCode;
use serde_json::json;
use std::{io::Read, path::PathBuf, process::ExitCode};

mod network;

const MAX_CONFIG_BYTES: u64 = 1_048_576;

#[derive(Parser)]
#[command(
    version,
    about = "DutKit authenticated loopback HTTP client and local configuration validation",
    after_help = "Network commands require --token-file or DUTKIT_TOKEN_FILE (protected file pathname). UART, debug, operator and lifecycle commands are not implemented. No physical devices are opened by this client."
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
    /// Query authenticated daemon health.
    Health,
    Devices {
        #[command(subcommand)]
        command: network::DevicesCommand,
    },
    Lease {
        #[command(subcommand)]
        command: network::LeaseCommand,
    },
    Jobs {
        #[command(subcommand)]
        command: network::JobsCommand,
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
    let yaml = std::str::from_utf8(&bytes).map_err(|_| "configuration must be UTF-8")?;
    let config = Config::parse(yaml)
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
