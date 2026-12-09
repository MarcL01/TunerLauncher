//! Inno Setup installers (Unicode Inno Setup 6.0 – 6.4).
//!
//! An Inno Setup installer is a native setup program with its data appended:
//!
//! ```text
//! setup executable          RCDATA resource 11111 = loader table (see `loader`)
//! …
//! setup data ID             64 bytes, e.g. "Inno Setup Setup Data (6.1.0) (u)"
//! setup block               header and records (see `setup_block`)
//! data block                data entries
//! …
//! file data chunks          compressed file contents (see `chunks`)
//! ```
//!
//! [`InnoSetup`] exposes the records TunerLauncher needs (files, registry
//! values, shortcuts and programs to run) and extracts files to their install
//! paths, such as `{app}/Holley.exe`. Extracted contents are verified against
//! the installer's SHA-1 or SHA-256 hashes.
//!
//! Not supported: installers older than 6.0, data split into separate files,
//! encrypted files, and zlib or bzip2 compression.

mod block;
mod call_filter;
mod chunks;
mod data;
mod fields;
mod header;
mod loader;
mod records;
mod setup_block;
mod version;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::output::OutputDir;
use crate::{Entry, Error, ExtractSummary, Installer, InstallerFormat, Result};
use data::DataEntry;
use setup_block::SetupRecords;

pub use header::Compression;
pub use records::{
    Conditions, FileFlag, InnoFile, InnoRegistryValue, InnoRunEntry, InnoShortcut, RegistryFlag,
    RegistryHive, RegistryValueType, RunFlag,
};
pub use version::InnoVersion;

const FORMAT: InstallerFormat = InstallerFormat::InnoSetup;

const SETUP_ID_LEN: usize = 64;

/// An Inno Setup installer.
pub struct InnoSetup<R> {
    reader: R,
    version: InnoVersion,
    records: SetupRecords,
    data_entries: Vec<DataEntry>,
    data_offset: u64,
}

impl InnoSetup<BufReader<File>> {
    /// Opens the installer at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(BufReader::new(File::open(path)?))
    }
}

impl<R: Read + Seek> InnoSetup<R> {
    /// Reads the installer's setup records.
    pub fn new(mut reader: R) -> Result<Self> {
        let loader = loader::find_loader_table(&mut reader)?
            .ok_or_else(|| Error::malformed(FORMAT, "no setup loader table"))?;
        if loader.data_offset == 0 {
            return Err(Error::unsupported(
                FORMAT,
                "file data stored in separate files",
            ));
        }

        reader.seek(SeekFrom::Start(loader.header_offset))?;
        let mut id = [0; SETUP_ID_LEN];
        reader.read_exact(&mut id)?;
        let version = InnoVersion::from_setup_id(&id)?;

        let setup_block = block::read_block(&mut reader)?;
        let data_block = block::read_block(&mut reader)?;
        let records = setup_block::parse_setup_block(&setup_block, version)?;
        let data_entries = setup_block::parse_data_block(
            &data_block,
            version,
            records.header.counts.data_entries,
        )?;

        if let Some(file) = records.files.iter().find(|file| {
            file.location
                .is_some_and(|location| location >= data_entries.len())
        }) {
            let detail = format!("{:?} refers to missing file data", file.destination);
            return Err(Error::malformed(FORMAT, detail));
        }

        Ok(Self {
            reader,
            version,
            records,
            data_entries,
            data_offset: loader.data_offset,
        })
    }

    /// The setup data format version.
    pub fn version(&self) -> InnoVersion {
        self.version
    }

    /// The application name (`AppName`).
    pub fn app_name(&self) -> &str {
        &self.records.header.app_name
    }

    /// The application name with its version (`AppVerName`).
    pub fn app_versioned_name(&self) -> &str {
        &self.records.header.app_versioned_name
    }

    /// The application ID (`AppId`).
    pub fn app_id(&self) -> &str {
        &self.records.header.app_id
    }

    /// The publisher (`AppPublisher`).
    pub fn app_publisher(&self) -> &str {
        &self.records.header.app_publisher
    }

    /// The application version (`AppVersion`).
    pub fn app_version(&self) -> &str {
        &self.records.header.app_version
    }

    /// The default install directory (`DefaultDirName`), with Inno Setup constants.
    pub fn default_dir_name(&self) -> &str {
        &self.records.header.default_dir_name
    }

    /// How file data is compressed.
    pub fn compression(&self) -> Compression {
        self.records.header.compression
    }

    /// The `[Files]` records.
    pub fn files(&self) -> &[InnoFile] {
        &self.records.files
    }

    /// The `[Registry]` records.
    pub fn registry_values(&self) -> &[InnoRegistryValue] {
        &self.records.registry_values
    }

    /// The `[Icons]` records.
    pub fn shortcuts(&self) -> &[InnoShortcut] {
        &self.records.shortcuts
    }

    /// The `[Run]` records.
    pub fn run_entries(&self) -> &[InnoRunEntry] {
        &self.records.run_entries
    }

    /// The `[UninstallRun]` records.
    pub fn uninstall_run_entries(&self) -> &[InnoRunEntry] {
        &self.records.uninstall_run_entries
    }

    /// The size of a stored file's contents, or `None` for external files.
    pub fn file_size(&self, file: &InnoFile) -> Option<u64> {
        file.location
            .and_then(|location| self.data_entries.get(location))
            .map(|data| data.file_size)
    }

    /// Calls `visit` with every stored file and its verified contents.
    ///
    /// Several files may share the same contents; each is visited. External
    /// files (not stored in the installer) are not visited.
    pub fn for_each_file(
        &mut self,
        mut visit: impl FnMut(&InnoFile, &[u8]) -> Result<()>,
    ) -> Result<()> {
        let mut files_by_location: BTreeMap<usize, Vec<&InnoFile>> = BTreeMap::new();
        for file in &self.records.files {
            if let Some(location) = file.location {
                files_by_location.entry(location).or_default().push(file);
            }
        }

        chunks::read_entries(
            &mut self.reader,
            self.data_offset,
            self.records.header.compression,
            &self.data_entries,
            files_by_location.keys().copied(),
            |location, contents| {
                for file in files_by_location.get(&location).into_iter().flatten() {
                    visit(file, contents)?;
                }
                Ok(())
            },
        )
    }
}

impl<R: Read + Seek> Installer for InnoSetup<R> {
    fn format(&self) -> InstallerFormat {
        FORMAT
    }

    fn entries(&self) -> Vec<Entry> {
        self.records
            .files
            .iter()
            .filter_map(|file| {
                let size = self.file_size(file)?;
                Some(Entry {
                    path: file.destination.replace('\\', "/"),
                    size,
                })
            })
            .collect()
    }

    fn extract_all(&mut self, destination: &Path) -> Result<ExtractSummary> {
        let mut output = OutputDir::create(destination)?;
        self.for_each_file(|file, contents| output.write_bytes(&file.destination, contents))?;
        for file in self
            .records
            .files
            .iter()
            .filter(|file| file.location.is_none())
        {
            let reason = format!(
                "external file {:?}, not stored in the installer",
                file.source
            );
            output.skip(&file.destination, reason);
        }
        Ok(output.finish())
    }
}

/// Returns whether `reader` is an Inno Setup executable.
pub(crate) fn is_inno_setup(reader: &mut (impl Read + Seek)) -> Result<bool> {
    Ok(loader::find_loader_table(reader)?.is_some())
}
