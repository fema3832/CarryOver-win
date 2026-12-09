mod choco_match;
mod drivers;
mod groups;
mod icons;
mod model;
mod pkg_search;
mod restore;
mod save;
mod scan;
mod screenshots;
mod ui;
mod util;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "carryover",
    about = "Carry your Windows setup over to a fresh install."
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
        /// Run only one restore step (apps, files, system, drivers, packages, privacy, extensions, bookmarks, profiles, settings, tweaks, scripts).
        #[arg(long)]
        step: Option<String>,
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
            step,
            folders_chosen,
        }) => match step {
            Some(step) => restore::restore_step(&snapshot, &step),
            None => restore::restore(&snapshot, folders_chosen),
        },
        None => ui::launch(),
    }
}
