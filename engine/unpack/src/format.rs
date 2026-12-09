//! Identifying which installer format a file uses.

use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::{Error, Result, advinst, cab, inno, sevenz};

/// Leading bytes of an OLE compound file, the container format of MSI packages.
const COMPOUND_FILE_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Leading bytes of a Windows PE executable.
const PE_MAGIC: &[u8] = b"MZ";

/// The installer and archive formats this crate can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstallerFormat {
    /// An Advanced Installer bootstrapper: a setup `.exe` with an appended payload table.
    AdvancedInstaller,
    /// A Windows Installer database (`.msi`).
    Msi,
    /// A Microsoft cabinet archive (`.cab`).
    Cabinet,
    /// A 7-Zip archive (`.7z`).
    SevenZip,
    /// An Inno Setup installer (`.exe`).
    InnoSetup,
}

impl fmt::Display for InstallerFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            Self::AdvancedInstaller => "Advanced Installer",
            Self::Msi => "MSI",
            Self::Cabinet => "cabinet",
            Self::SevenZip => "7z",
            Self::InnoSetup => "Inno Setup",
        };
        f.write_str(name)
    }
}

/// Determines the format of the file at `path` from its contents.
///
/// The file extension is ignored: vendors rename installers freely, and
/// download tools sometimes change extensions.
pub fn detect_format(path: &Path) -> Result<InstallerFormat> {
    let mut file = File::open(path)?;
    let mut magic = [0_u8; 8];
    let magic_len = read_up_to(&mut file, &mut magic)?;
    let magic = &magic[..magic_len];

    if magic.starts_with(sevenz::MAGIC) {
        return Ok(InstallerFormat::SevenZip);
    }
    if magic.starts_with(COMPOUND_FILE_MAGIC) {
        return Ok(InstallerFormat::Msi);
    }
    if magic.starts_with(cab::MAGIC) {
        return Ok(InstallerFormat::Cabinet);
    }
    if magic.starts_with(PE_MAGIC) {
        if inno::is_inno_setup(&mut file)? {
            return Ok(InstallerFormat::InnoSetup);
        }
        if advinst::has_bundle_footer(&mut file)? {
            return Ok(InstallerFormat::AdvancedInstaller);
        }
    }
    Err(Error::UnrecognizedFormat)
}

/// Reads as many bytes as are available, up to `buffer.len()`.
fn read_up_to(reader: &mut impl Read, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn detect_bytes(bytes: &[u8]) -> Result<InstallerFormat> {
        let mut file = tempfile::NamedTempFile::new()?;
        file.write_all(bytes)?;
        detect_format(file.path())
    }

    #[test]
    fn recognizes_container_signatures() -> Result<()> {
        assert_eq!(
            detect_bytes(b"7z\xBC\xAF\x27\x1C\x00\x04")?,
            InstallerFormat::SevenZip
        );
        assert_eq!(detect_bytes(COMPOUND_FILE_MAGIC)?, InstallerFormat::Msi);
        assert_eq!(detect_bytes(b"MSCF\0\0\0\0")?, InstallerFormat::Cabinet);
        Ok(())
    }

    #[test]
    fn rejects_plain_executables_and_unknown_files() {
        assert!(matches!(
            detect_bytes(b"MZ\x90\0plain"),
            Err(Error::UnrecognizedFormat)
        ));
        assert!(matches!(
            detect_bytes(b"hello"),
            Err(Error::UnrecognizedFormat)
        ));
        assert!(matches!(detect_bytes(b""), Err(Error::UnrecognizedFormat)));
    }
}
