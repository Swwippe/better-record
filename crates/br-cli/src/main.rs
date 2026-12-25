//! `br`: headless front end to the engine. Commands are added as the engine
//! gains the matching capability (`probe`, then `record` and `export`).

#![forbid(unsafe_code)]
// A CLI reports to the terminal.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod probe;
mod record;
mod recover;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(name = "br", version, about = "Better Record command line")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Show the clock, DPI awareness, displays and capturable windows.
    Probe {
        /// Print machine-readable JSON instead of a table.
        #[arg(long)]
        json: bool,
    },
    /// Record the screen or a window into a `.brec` bundle (`--out`), or
    /// measure capture without writing anything (`--dry`).
    Record(record::RecordArgs),
    /// Repair a bundle left `recording` by a crash. Does nothing to a
    /// complete or already recovered bundle.
    Recover(recover::RecoverArgs),
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    match Cli::parse().command {
        Command::Probe { json } => probe::run(json),
        Command::Record(args) => record::run(&args),
        Command::Recover(args) => recover::run(&args),
    }
}
