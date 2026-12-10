//! Native-v2 transport companion. No signing key is accepted by this binary.
use clap::{Parser, Subcommand};
use ippan_pv_agent::native_anchor::{self, Client, Instance};
use std::{fs, path::PathBuf, time::Duration};
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    VerifyRecord {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        envelope: PathBuf,
    },
    Profile {
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        envelope: PathBuf,
        #[arg(long)]
        produced_at_logical: u64,
    },
    Prepare {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        request: PathBuf,
        #[arg(long)]
        endpoint: String,
        #[arg(long)]
        node_id: String,
    },
    StableProfile {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        record: PathBuf,
        #[arg(long)]
        envelope: PathBuf,
    },
    Submit {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long)]
        token_env: String,
        #[arg(long, default_value_t = 30)]
        timeout_seconds: u64,
    },
    Reconcile {
        #[arg(long)]
        directory: PathBuf,
        #[arg(long, default_value_t = 30)]
        timeout_seconds: u64,
    },
    Status {
        #[arg(long)]
        directory: PathBuf,
    },
}
fn run() -> anyhow::Result<serde_json::Value> {
    Ok(match Cli::parse().command {
        Command::VerifyRecord { record, envelope } => {
            native_anchor::verify_record(&fs::read(record)?, &fs::read(envelope)?)?
        }
        Command::Profile {
            record,
            envelope,
            produced_at_logical,
        } => native_anchor::profile_artifacts(
            &fs::read(record)?,
            &fs::read(envelope)?,
            produced_at_logical,
        )?,
        Command::Prepare {
            directory,
            request,
            endpoint,
            node_id,
        } => serde_json::to_value(native_anchor::prepare(
            &directory,
            Instance { endpoint, node_id },
            serde_json::from_slice(&fs::read(request)?)?,
        )?)?,
        Command::StableProfile {
            directory,
            record,
            envelope,
        } => native_anchor::stable_profile(&directory, &fs::read(record)?, &fs::read(envelope)?)?,
        Command::Status { directory } => serde_json::to_value(native_anchor::status(&directory)?)?,
        Command::Submit {
            directory,
            token_env,
            timeout_seconds,
        } => {
            let j = native_anchor::status(&directory)?;
            let token = std::env::var(token_env)
                .map_err(|_| anyhow::anyhow!("NATIVE_API_TOKEN_REQUIRED"))?;
            serde_json::to_value(
                Client::new(
                    j.instance,
                    Some(token),
                    Duration::from_secs(timeout_seconds),
                )?
                .submit(&directory)?,
            )?
        }
        Command::Reconcile {
            directory,
            timeout_seconds,
        } => {
            let j = native_anchor::status(&directory)?;
            serde_json::to_value(
                Client::new(j.instance, None, Duration::from_secs(timeout_seconds))?
                    .reconcile(&directory)?,
            )?
        }
    })
}
fn main() {
    match run() {
        Ok(v) => println!("{}", serde_json::to_string(&v).expect("JSON")),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2)
        }
    }
}
