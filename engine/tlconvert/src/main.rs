//! `tlconvert`: the command-line front end for the TunerLauncher conversion engine.
//!
//! It currently inspects and unpacks the vendor installers that users download
//! themselves; later stages of the conversion pipeline will be added here.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tl_unpack::Installer;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show an installer's format and the files it contains.
    Inspect {
        /// The installer (setup .exe, .msi, .cab or .7z).
        installer: PathBuf,
    },
    /// Extract every file from an installer.
    Extract {
        /// The installer (setup .exe, .msi, .cab or .7z).
        installer: PathBuf,
        /// The directory to extract into; created if it doesn't exist.
        output: PathBuf,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Inspect { installer } => inspect(&installer),
        Command::Extract { installer, output } => extract(&installer, &output),
    }
}

fn inspect(path: &Path) -> Result<()> {
    let installer = open(path)?;
    let entries = installer.entries();
    let total_size: u64 = entries.iter().map(|entry| entry.size).sum();

    println!(
        "{}: {}, {} files, {total_size} bytes",
        path.display(),
        installer.format(),
        entries.len()
    );
    for entry in &entries {
        println!("{:>12}  {}", entry.size, entry.path);
    }
    Ok(())
}

fn extract(path: &Path, output: &Path) -> Result<()> {
    let mut installer = open(path)?;
    let summary = installer
        .extract_all(output)
        .with_context(|| format!("failed to extract {}", path.display()))?;

    println!(
        "Extracted {} files ({} bytes) to {}",
        summary.files_written,
        summary.bytes_written,
        output.display()
    );
    for skipped in &summary.skipped {
        println!("Skipped {}: {}", skipped.path, skipped.reason);
    }
    Ok(())
}

fn open(path: &Path) -> Result<Box<dyn Installer>> {
    tl_unpack::open(path).with_context(|| format!("failed to read {}", path.display()))
}
