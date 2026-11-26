mod choco_match;
mod drivers;
mod groups;
mod model;
mod restore;
mod save;
mod scan;
mod ui;
mod util;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "reinstall-helper",
    about = "Save a Windows setup and restore it after a reinstall."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Put the snapshot back. Asks nothing.
    Restore {
        #[arg(long)]
        snapshot: PathBuf,
    },
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Cmd::Restore { snapshot }) => restore::restore(&snapshot),
        None => ui::launch(),
    }
}
