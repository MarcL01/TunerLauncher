//! Parsing the two setup blocks.
//!
//! The first block holds the setup header followed by every record list, in
//! this order: languages, messages, permissions, types, components, tasks,
//! directories, files, icons, INI entries, registry entries, delete entries,
//! uninstall delete entries, run entries and uninstall run entries. After the
//! lists come the wizard images and, depending on settings, a decompressor and
//! a decryption DLL. Nothing may follow.
//!
//! The second block holds the data entries.

use super::InnoVersion;
use super::data::{DataEntry, read_data_entry};
use super::fields::Fields;
use super::header::{Compression, SetupHeader, read_header};
use super::records::{
    self, InnoFile, InnoRegistryValue, InnoRunEntry, InnoShortcut, read_file, read_registry_value,
    read_run_entry, read_shortcut,
};
use crate::{Error, InstallerFormat, Result};

/// The contents of the first setup block.
#[derive(Debug, Clone)]
pub(super) struct SetupRecords {
    pub header: SetupHeader,
    pub files: Vec<InnoFile>,
    pub registry_values: Vec<InnoRegistryValue>,
    pub shortcuts: Vec<InnoShortcut>,
    pub run_entries: Vec<InnoRunEntry>,
    pub uninstall_run_entries: Vec<InnoRunEntry>,
}

/// Parses the first setup block.
pub(super) fn parse_setup_block(block: &[u8], version: InnoVersion) -> Result<SetupRecords> {
    let fields = &mut Fields::new(block);
    let header = read_header(fields, version)?;
    let counts = header.counts;

    skip_each(fields, counts.languages, records::skip_language)?;
    skip_each(fields, counts.messages, records::skip_message)?;
    skip_each(fields, counts.permissions, records::skip_permission)?;
    skip_each(fields, counts.types, records::skip_type)?;
    skip_each(fields, counts.components, records::skip_component)?;
    skip_each(fields, counts.tasks, records::skip_task)?;
    skip_each(fields, counts.directories, records::skip_directory)?;
    let files = read_each(fields, counts.files, read_file)?;
    let shortcuts = read_each(fields, counts.icons, |fields| {
        read_shortcut(fields, version)
    })?;
    skip_each(fields, counts.ini_entries, records::skip_ini_entry)?;
    let registry_values = read_each(fields, counts.registry_entries, read_registry_value)?;
    skip_each(fields, counts.delete_entries, records::skip_delete_entry)?;
    skip_each(
        fields,
        counts.uninstall_delete_entries,
        records::skip_delete_entry,
    )?;
    let run_entries = read_each(fields, counts.run_entries, |fields| {
        read_run_entry(fields, version)
    })?;
    let uninstall_run_entries = read_each(fields, counts.uninstall_run_entries, |fields| {
        read_run_entry(fields, version)
    })?;

    skip_wizard_images(fields)?; // large images
    skip_wizard_images(fields)?; // small images
    if matches!(header.compression, Compression::Zlib | Compression::Bzip2) {
        fields.skip_strings(1)?; // decompressor DLL
    }
    if header.encryption_used && version < InnoVersion::V6_4_0 {
        fields.skip_strings(1)?; // decryption DLL
    }
    expect_end(fields, "setup")?;

    Ok(SetupRecords {
        header,
        files,
        registry_values,
        shortcuts,
        run_entries,
        uninstall_run_entries,
    })
}

/// Parses the second setup block.
pub(super) fn parse_data_block(
    block: &[u8],
    version: InnoVersion,
    count: usize,
) -> Result<Vec<DataEntry>> {
    let fields = &mut Fields::new(block);
    let entries = read_each(fields, count, |fields| read_data_entry(fields, version))?;
    expect_end(fields, "data entry")?;
    Ok(entries)
}

fn read_each<T>(
    fields: &mut Fields<'_>,
    count: usize,
    mut read: impl FnMut(&mut Fields<'_>) -> Result<T>,
) -> Result<Vec<T>> {
    (0..count).map(|_| read(fields)).collect()
}

fn skip_each(
    fields: &mut Fields<'_>,
    count: usize,
    skip: impl Fn(&mut Fields<'_>) -> Result<()>,
) -> Result<()> {
    (0..count).try_for_each(|_| skip(fields))
}

fn skip_wizard_images(fields: &mut Fields<'_>) -> Result<()> {
    let count = fields.u32()? as usize;
    fields.skip_strings(count)
}

/// Fails unless the whole block was consumed, which catches layout mistakes.
fn expect_end(fields: &Fields<'_>, block_name: &str) -> Result<()> {
    match fields.remaining() {
        0 => Ok(()),
        extra => {
            let detail = format!("{extra} unexpected bytes at the end of the {block_name} block");
            Err(Error::malformed(InstallerFormat::InnoSetup, detail))
        }
    }
}
