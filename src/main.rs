//! `ethrex-stack`: one command that runs a complete Ethereum node.

mod doctor;
mod plan;
mod releases;
mod supervisor;

use clap::{Parser, Subcommand};
use std::process::ExitCode;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Download what is missing, then run the node until it is stopped
    Up(Box<plan::UpArgs>),
    /// Check a running node and say what is wrong with it
    Doctor(plan::DataArgs),
    /// Print the releases this version runs
    Versions,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Up(args) => supervisor::up(&args).map(|()| true),
        Command::Doctor(args) => doctor::run(&args),
        Command::Versions => {
            for release in [releases::ETHLAMBDA, releases::COMMIT_BOOST] {
                println!("{} {}", release.name, release.version);
            }
            Ok(true)
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}
