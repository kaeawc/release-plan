//! Decides what a push, tag or pull request would release, before anything builds.

use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
#[command(name = "release-plan", version, about)]
struct Cli {}

fn main() -> ExitCode {
    let Cli {} = Cli::parse();
    ExitCode::SUCCESS
}
