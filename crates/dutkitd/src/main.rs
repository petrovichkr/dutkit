#[cfg(target_os = "linux")]
mod linux {
    use clap::{Parser, Subcommand};
    use dutkitd::{server::GatewayServer, startup::StartupPaths};
    use std::{
        path::PathBuf,
        process::ExitCode,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    #[derive(Parser)]
    #[command(
        name = "dutkitd",
        version,
        about = "Authorized loopback mock-only DutKit gateway; no physical device backend"
    )]
    struct Cli {
        #[command(subcommand)]
        command: Command,
    }
    #[derive(Subcommand)]
    enum Command {
        /// Local-only administration of protected personal bearer files.
        Credentials {
            #[command(subcommand)]
            command: crate::credential_admin::Command,
        },
        /// Start HTTP/MCP using explicit protected configuration and mock fixtures.
        Serve {
            #[arg(long)]
            config: PathBuf,
            /// Existing absolute, owner-only 0700 directory.
            #[arg(long)]
            runtime_dir: PathBuf,
            /// Owner-only 0600 personal credential digest store.
            #[arg(long)]
            credentials: PathBuf,
            /// Owner-only 0600 explicit synthetic fixtures; never discovers hardware.
            #[arg(long)]
            mock_fixtures: PathBuf,
            /// Override configured port (0 selects an ephemeral development port).
            #[arg(long)]
            listen_port: Option<u16>,
            /// Additional exact loopback Host authority, including forwarding port.
            #[arg(long)]
            allow_host: Vec<String>,
            /// Enable the fixed local operator socket using a protected UID policy file.
            #[arg(long)]
            operator_policy: Option<PathBuf>,
        },
    }

    #[tokio::main]
    pub async fn run() -> ExitCode {
        let cli = match Cli::try_parse() {
            Ok(cli) => cli,
            Err(error)
                if matches!(
                    error.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                ) =>
            {
                print!("{error}");
                return ExitCode::SUCCESS;
            }
            Err(_) => {
                eprintln!(
                    "{}",
                    serde_json::json!({"event":"error","message":"invalid command arguments"})
                );
                return ExitCode::from(2);
            }
        };
        if let Command::Credentials { command } = cli.command {
            return crate::credential_admin::run(command);
        }
        let Command::Serve {
            config,
            runtime_dir,
            credentials,
            mock_fixtures,
            listen_port,
            allow_host,
            operator_policy,
        } = cli.command
        else {
            unreachable!()
        };
        let paths = StartupPaths {
            config,
            runtime_dir,
            credentials,
            fixtures: mock_fixtures,
        };
        let server = match GatewayServer::bind_with_operator(
            &paths,
            listen_port,
            allow_host,
            operator_policy.as_deref(),
        )
        .await
        {
            Ok(server) => server,
            Err(error) => {
                eprintln!(
                    "{}",
                    serde_json::json!({"event":"error","message":error.to_string()})
                );
                return ExitCode::FAILURE;
            }
        };
        let mut term = match tokio::signal::unix::signal(
            tokio::signal::unix::SignalKind::terminate(),
        ) {
            Ok(term) => term,
            Err(_) => {
                let _ = server.run(async {}).await;
                eprintln!(
                    "{}",
                    serde_json::json!({"event":"error","message":"shutdown signal registration failed"})
                );
                return ExitCode::FAILURE;
            }
        };
        let address = match server.address() {
            Ok(address) => address,
            Err(_) => return ExitCode::FAILURE,
        };
        eprintln!(
            "{}",
            serde_json::json!({"event":"ready","address":address.to_string(),"backend":"mock"})
        );
        let failed_signal = Arc::new(AtomicBool::new(false));
        let failed = failed_signal.clone();
        let result = server.run(async move {
            tokio::select! {
                result = tokio::signal::ctrl_c() => { if result.is_err() { failed.store(true, Ordering::Release); } },
                _ = term.recv() => {},
            }
        }).await;
        match result {
            Ok(_) if !failed_signal.load(Ordering::Acquire) => ExitCode::SUCCESS,
            _ => {
                eprintln!(
                    "{}",
                    serde_json::json!({"event":"error","message":"gateway shutdown could not be confirmed"})
                );
                ExitCode::FAILURE
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(target_os = "linux")]
    {
        linux::run()
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("dutkitd: Linux is required");
        std::process::ExitCode::FAILURE
    }
}
#[cfg(target_os = "linux")]
mod credential_admin;
