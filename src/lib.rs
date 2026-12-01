mod choco_match;
mod drivers;
mod groups;
mod icons;
mod model;
mod restore;
mod save;
mod scan;
mod theme;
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
    /// Put the snapshot back. Asks which saved folders to copy, then continues on its own.
    Restore {
        #[arg(long)]
        snapshot: PathBuf,
        /// Set on the elevated relaunch so the folder list is not asked twice.
        #[arg(long, hide = true)]
        folders_chosen: bool,
    },
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Cmd::Restore {
            snapshot,
            folders_chosen,
        }) => restore::restore(&snapshot, folders_chosen),
        None => ui::launch(),
    }
}
