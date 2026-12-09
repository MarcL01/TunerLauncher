//! Static readers for the Windows installer formats used by engine-tuning software.
//!
//! Nothing in this crate runs installer code. Every format is parsed directly
//! from its bytes, so installers can be inspected and unpacked on any platform
//! without trusting them.
//!
//! | Format | Module | Notes |
//! |---|---|---|
//! | Advanced Installer bootstrapper | [`advinst`] | Payload table appended to the setup `.exe` |
//! | Windows Installer database | [`msi`] | Tables plus embedded cabinets |
//! | Microsoft cabinet | [`cab`] | Stored and MSZIP folders |
//! | 7-Zip archive | [`sevenz`] | LZMA, LZMA2 and BCJ filters |
//! | Inno Setup 6.x | [`inno`] | Unencrypted, single-file installers |
//!
//! Each module exposes a format-specific reader with its full metadata (MSI
//! tables, Inno registry entries, …). All readers also implement the common
//! [`Installer`] trait, used by [`open`] when the format isn't known in advance.
//!
//! ```no_run
//! use std::path::Path;
//!
//! let mut installer = tl_unpack::open(Path::new("setup.exe"))?;
//! for entry in installer.entries() {
//!     println!("{} ({} bytes)", entry.path, entry.size);
//! }
//! installer.extract_all(Path::new("unpacked"))?;
//! # Ok::<(), tl_unpack::Error>(())
//! ```

pub mod advinst;
pub mod cab;
pub mod inno;
pub mod msi;
pub mod sevenz;

mod binary;
mod error;
mod format;
mod output;
#[cfg(test)]
mod test_support;

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

pub use error::{Error, Result};
pub use format::{InstallerFormat, detect_format};
pub use output::{ExtractSummary, SkippedEntry};

/// One file inside an installer, as shown in listings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Path of the file inside the installer, using `/` as the separator.
    pub path: String,
    /// Uncompressed size in bytes.
    pub size: u64,
}

/// Behavior shared by every installer reader.
pub trait Installer {
    /// The format this reader handles.
    fn format(&self) -> InstallerFormat;

    /// Lists the files contained in the installer.
    fn entries(&self) -> Vec<Entry>;

    /// Extracts every file below `destination`, creating it if needed.
    ///
    /// Entry paths are sanitized so nothing can be written outside
    /// `destination`. Entries that cannot be extracted are listed in the
    /// returned summary instead of aborting the whole extraction.
    fn extract_all(&mut self, destination: &Path) -> Result<ExtractSummary>;
}

/// Detects the format of the file at `path` and opens it with the matching reader.
pub fn open(path: &Path) -> Result<Box<dyn Installer>> {
    let installer: Box<dyn Installer> = match detect_format(path)? {
        InstallerFormat::AdvancedInstaller => Box::new(advinst::Bundle::open(path)?),
        InstallerFormat::Msi => Box::new(crate::msi::MsiPackage::open(path)?),
        InstallerFormat::Cabinet => Box::new(cab::Cabinet::new(BufReader::new(File::open(path)?))?),
        InstallerFormat::SevenZip => Box::new(sevenz::SevenZipArchive::open(path)?),
        InstallerFormat::InnoSetup => Box::new(inno::InnoSetup::open(path)?),
    };
    Ok(installer)
}
