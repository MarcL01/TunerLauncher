//! Writing extracted files safely.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

use crate::{Error, Result};

/// What an extraction produced.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractSummary {
    /// Number of files written.
    pub files_written: usize,
    /// Total bytes written.
    pub bytes_written: u64,
    /// Entries that were not extracted, with the reason.
    pub skipped: Vec<SkippedEntry>,
}

/// An entry that was deliberately not extracted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedEntry {
    /// The entry's path inside the installer.
    pub path: String,
    /// Why it was skipped.
    pub reason: String,
}

/// An extraction destination that refuses unsafe paths and duplicate writes.
///
/// Installer entry names come from untrusted input. They are sanitized with
/// [`sanitize_entry_path`] before anything touches the filesystem; entries
/// whose names are unsafe are skipped and reported in the summary. Windows paths
/// are case-insensitive, and macOS volumes usually are too, so two entries that
/// differ only in case are treated as the same file: the first one wins and
/// later ones are reported as skipped.
pub(crate) struct OutputDir {
    root: PathBuf,
    written: HashSet<String>,
    summary: ExtractSummary,
}

impl OutputDir {
    /// Prepares `root` (creating it if needed) as an extraction destination.
    pub(crate) fn create(root: &Path) -> Result<Self> {
        fs::create_dir_all(root)?;
        Ok(Self {
            root: root.to_path_buf(),
            written: HashSet::new(),
            summary: Default::default(),
        })
    }

    /// Writes the contents of `reader` to the entry called `entry_name`.
    pub(crate) fn write(
        &mut self,
        entry_name: &str,
        reader: &mut (impl Read + ?Sized),
    ) -> Result<()> {
        let relative = match sanitize_entry_path(entry_name) {
            Ok(relative) => relative,
            Err(error) => return self.skip_contents(entry_name, error.to_string(), reader),
        };
        let key = relative.to_string_lossy().to_lowercase();
        if !self.written.insert(key) {
            let reason = "another entry was already extracted to the same path";
            return self.skip_contents(entry_name, reason, reader);
        }

        let path = self.root.join(&relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = BufWriter::new(File::create(&path)?);
        let bytes = io::copy(reader, &mut file)?;
        file.flush()?;

        self.summary.files_written += 1;
        self.summary.bytes_written += bytes;
        Ok(())
    }

    /// Writes `contents` to the entry called `entry_name`.
    pub(crate) fn write_bytes(&mut self, entry_name: &str, contents: &[u8]) -> Result<()> {
        self.write(entry_name, &mut &contents[..])
    }

    /// Records that `entry_name` was not extracted and discards its contents,
    /// so callers reading from a shared stream stay in sync.
    fn skip_contents(
        &mut self,
        entry_name: &str,
        reason: impl Into<String>,
        reader: &mut (impl Read + ?Sized),
    ) -> Result<()> {
        self.skip(entry_name, reason);
        io::copy(reader, &mut io::sink())?;
        Ok(())
    }

    /// Records that `entry_name` was not extracted.
    pub(crate) fn skip(&mut self, entry_name: &str, reason: impl Into<String>) {
        self.summary.skipped.push(SkippedEntry {
            path: entry_name.to_owned(),
            reason: reason.into(),
        });
    }

    /// Finishes the extraction and returns what it produced.
    pub(crate) fn finish(self) -> ExtractSummary {
        self.summary
    }
}

/// Converts an entry name from an installer into a relative path that cannot
/// escape the extraction directory.
///
/// Both `\` and `/` are treated as separators. Empty and `.` components are
/// dropped. The name is rejected if it contains `..`, a drive letter or other
/// `:` (which also covers NTFS alternate data streams), a NUL byte, or nothing
/// at all.
pub(crate) fn sanitize_entry_path(entry_name: &str) -> Result<PathBuf> {
    let unsafe_path = || Error::UnsafePath(entry_name.to_owned());

    let mut path = PathBuf::new();
    for component in entry_name.split(['\\', '/']) {
        match component {
            "" | "." => continue,
            ".." => return Err(unsafe_path()),
            _ if component.contains([':', '\0']) => return Err(unsafe_path()),
            _ => path.push(component),
        }
    }

    // Defense in depth: the result must consist of plain names only.
    let only_names = path.components().all(|c| matches!(c, Component::Normal(_)));
    if path.as_os_str().is_empty() || !only_names {
        return Err(unsafe_path());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_windows_and_posix_separators() -> Result<()> {
        let expected: PathBuf = ["{app}", "USBDriver", "slabvcp.inf"].iter().collect();
        assert_eq!(
            sanitize_entry_path(r"{app}\USBDriver\slabvcp.inf")?,
            expected
        );
        assert_eq!(
            sanitize_entry_path("{app}/USBDriver//./slabvcp.inf")?,
            expected
        );
        Ok(())
    }

    #[test]
    fn rejects_paths_that_escape_the_destination() {
        for name in [
            r"..\evil.dll",
            "a/../../evil.dll",
            r"C:\Windows\evil.dll",
            "file.txt:hidden-stream",
            "",
            r".\.\",
            "nul\0byte",
        ] {
            assert!(
                matches!(sanitize_entry_path(name), Err(Error::UnsafePath(_))),
                "{name:?} should be rejected"
            );
        }
    }

    #[test]
    fn unsafe_entries_are_skipped_not_written() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let destination = directory.path().join("out");
        let mut output = OutputDir::create(&destination)?;
        output.write_bytes("../escape.txt", b"x")?;
        output.write_bytes("{code:GetDir}/file.txt", b"x")?;
        let summary = output.finish();

        assert_eq!(summary.files_written, 0);
        assert_eq!(summary.skipped.len(), 2);
        assert!(!directory.path().join("escape.txt").exists());
        Ok(())
    }

    #[test]
    fn duplicate_paths_differing_only_in_case_are_skipped() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let mut output = OutputDir::create(directory.path())?;
        output.write_bytes("app/Setup.exe", b"first")?;
        output.write_bytes(r"APP\setup.EXE", b"second")?;
        let summary = output.finish();

        assert_eq!(summary.files_written, 1);
        assert_eq!(summary.bytes_written, 5);
        assert_eq!(summary.skipped.len(), 1);
        assert_eq!(fs::read(directory.path().join("app/Setup.exe"))?, b"first");
        Ok(())
    }
}
