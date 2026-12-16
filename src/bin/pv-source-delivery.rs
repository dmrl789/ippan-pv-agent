//! Deliver a previously built signed bundle to Energy L2; never publish to L1.
use clap::{Parser, Subcommand};
use ippan_pv_agent::source_delivery::{self, Destination};
use std::{path::PathBuf, time::Duration};
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Action,
}
#[derive(Subcommand)]
enum Action {
    Prepare {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        bundle: PathBuf,
        #[arg(long)]
        endpoint: String,
        #[arg(long)]
        organization: String,
        #[arg(long)]
        plant: String,
        #[arg(long)]
        source_id: String,
    },
    Deliver {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        token_env: String,
    },
    Status {
        #[arg(long)]
        directory: PathBuf,
    },
}
fn run() -> ippan_pv_agent::Result<()> {
    let job = match Cli::parse().command {
        Action::Prepare {
            directory,
            bundle,
            endpoint,
            organization,
            plant,
            source_id,
        } => source_delivery::prepare(
            &directory,
            Destination {
                endpoint,
                organization,
                plant,
                source_id,
            },
            &std::fs::read(bundle.join("canonical-record.json"))?,
            &std::fs::read(bundle.join("signature-envelope.json"))?,
        )?,
        Action::Deliver {
            directory,
            token_env,
        } => {
            let token = std::env::var(token_env).map_err(|_| {
                ippan_pv_agent::Error::Anchor("L2_DELIVERY_CREDENTIAL_UNAVAILABLE".into())
            })?;
            source_delivery::deliver(&directory, &token, Duration::from_secs(10))?
        }
        Action::Status { directory } => source_delivery::status(&directory)?,
    };
    println!("{}", serde_json::to_string_pretty(&job)?);
    Ok(())
}
fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
