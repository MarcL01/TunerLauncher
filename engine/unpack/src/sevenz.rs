//! 7-Zip archives, as nested inside Advanced Installer bundles.
//!
//! Decoding is delegated to the `sevenz-rust2` crate; this module adapts it to
//! the crate's error handling and safe extraction.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek};
use std::path::Path;

use sevenz_rust2::{ArchiveReader, Password};

use crate::output::OutputDir;
use crate::{Entry, Error, ExtractSummary, Installer, InstallerFormat, Result};

/// Leading bytes of every 7z archive.
pub const MAGIC: &[u8] = b"7z\xBC\xAF\x27\x1C";

const FORMAT: InstallerFormat = InstallerFormat::SevenZip;

/// A 7z archive read from any seekable stream.
pub struct SevenZipArchive<R: Read + Seek> {
    reader: ArchiveReader<R>,
}

impl SevenZipArchive<BufReader<File>> {
    /// Opens the archive at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(BufReader::new(File::open(path)?))
    }
}

impl<R: Read + Seek> SevenZipArchive<R> {
    /// Reads the archive's headers. Encrypted archives are not supported.
    pub fn new(reader: R) -> Result<Self> {
        let reader = ArchiveReader::new(reader, Password::empty()).map_err(convert_error)?;
        Ok(Self { reader })
    }

    /// Calls `visit` with every file (directories are skipped) and a reader
    /// over its contents, in storage order.
    pub fn for_each_file(
        &mut self,
        mut visit: impl FnMut(&str, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        self.reader
            .for_each_entries(|entry, contents| {
                if !entry.is_directory() {
                    // Tunnel our errors through the library's I/O variant.
                    visit(entry.name(), contents)
                        .map_err(|error| sevenz_rust2::Error::from(io::Error::from(error)))?;
                }
                Ok(true)
            })
            .map_err(convert_error)
    }
}

impl<R: Read + Seek> Installer for SevenZipArchive<R> {
    fn format(&self) -> InstallerFormat {
        FORMAT
    }

    fn entries(&self) -> Vec<Entry> {
        self.reader
            .archive()
            .files
            .iter()
            .filter(|entry| !entry.is_directory())
            .map(|entry| Entry {
                path: entry.name().replace('\\', "/"),
                size: entry.size(),
            })
            .collect()
    }

    fn extract_all(&mut self, destination: &Path) -> Result<ExtractSummary> {
        let mut output = OutputDir::create(destination)?;
        self.for_each_file(|name, contents| output.write(name, contents))?;
        Ok(output.finish())
    }
}

/// Converts a `sevenz-rust2` error, recovering errors tunneled through I/O.
fn convert_error(error: sevenz_rust2::Error) -> Error {
    match error {
        sevenz_rust2::Error::Io(error, _) | sevenz_rust2::Error::FileOpen(error, _) => {
            Error::from(error)
        }
        sevenz_rust2::Error::UnsupportedCompressionMethod(method) => {
            Error::unsupported(FORMAT, format!("compression method {method}"))
        }
        sevenz_rust2::Error::PasswordRequired => Error::unsupported(FORMAT, "encrypted archives"),
        other => Error::malformed(FORMAT, other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::sample_data;
    use std::io::Cursor;

    fn build_archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).expect("writer");
        for (name, data) in files {
            let entry = sevenz_rust2::ArchiveEntry::new_file(name);
            writer
                .push_archive_entry(entry, Some(*data))
                .expect("add entry");
        }
        writer.finish().expect("finish archive").into_inner()
    }

    #[test]
    fn lists_and_extracts_files() -> Result<()> {
        let large = sample_data(100_000);
        let bytes = build_archive(&[("NSP/NSP.exe", &large), ("NSP/readme.txt", b"hi")]);
        assert!(bytes.starts_with(MAGIC));

        let mut archive = SevenZipArchive::new(Cursor::new(bytes))?;
        assert_eq!(
            archive.entries(),
            [
                Entry {
                    path: "NSP/NSP.exe".into(),
                    size: 100_000
                },
                Entry {
                    path: "NSP/readme.txt".into(),
                    size: 2
                },
            ]
        );

        let directory = tempfile::tempdir()?;
        let summary = archive.extract_all(directory.path())?;
        assert_eq!(summary.files_written, 2);
        assert_eq!(std::fs::read(directory.path().join("NSP/NSP.exe"))?, large);
        Ok(())
    }

    #[test]
    fn visitor_errors_are_returned_unchanged() -> Result<()> {
        let bytes = build_archive(&[("a.txt", b"x")]);
        let mut archive = SevenZipArchive::new(Cursor::new(bytes))?;
        let result = archive.for_each_file(|_, _| Err(Error::UnsafePath("a.txt".into())));
        assert!(matches!(result, Err(Error::UnsafePath(_))));
        Ok(())
    }

    #[test]
    fn rejects_garbage() {
        let result = SevenZipArchive::new(Cursor::new(b"7z\xBC\xAF\x27\x1Cgarbage".to_vec()));
        assert!(matches!(
            result,
            Err(Error::Malformed { .. } | Error::Io(_))
        ));
    }
}
