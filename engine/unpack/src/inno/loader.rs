//! Finding the setup data inside an Inno Setup executable.
//!
//! The setup `.exe` carries a 44-byte *loader table* as `RCDATA` resource
//! 11111. It records where the setup records and the file data start:
//!
//! ```text
//! magic (12 bytes), revision (u32, = 1), total size (u32),
//! embedded setup exe offset, size and CRC-32 (3 × u32),
//! setup header offset (u32), file data offset (u32),
//! CRC-32 of the preceding 40 bytes (u32)
//! ```

use std::io::{Read, Seek};

use object::LittleEndian as LE;
use object::pe::{ImageNtHeaders32, ImageNtHeaders64};
use object::read::pe::{
    ImageNtHeaders, PeFile, ResourceDirectory, ResourceDirectoryTable, ResourceNameOrId,
};
use object::read::{ReadCache, ReadRef};

use crate::binary::{ByteReader, read_at};
use crate::{Error, InstallerFormat, Result};

const FORMAT: InstallerFormat = InstallerFormat::InnoSetup;

const RT_RCDATA: u16 = 10;
const LOADER_RESOURCE_ID: u16 = 11111;
const LOADER_TABLE_LEN: usize = 44;
const LOADER_TABLE_CRC_OFFSET: usize = 40;
const SUPPORTED_REVISION: u32 = 1;

/// Loader table magics used by Inno Setup 5.1.5 and later.
const LOADER_MAGICS: [&[u8; 12]; 2] = [b"rDlPtS\xCD\xE6\xD7{\x0B*", b"nS5W7dT\x83\xAA\x1B\x0Fj"];

/// Where an installer's setup records and file data are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LoaderTable {
    /// Offset of the setup data ID, which is followed by the setup blocks.
    pub header_offset: u64,
    /// Offset of the file data chunks, or 0 if they are in separate files.
    pub data_offset: u64,
}

/// Reads the loader table, or returns `None` if `reader` is not an Inno Setup executable.
pub(super) fn find_loader_table(reader: &mut (impl Read + Seek)) -> Result<Option<LoaderTable>> {
    let resource = {
        let cache = ReadCache::new(&mut *reader);
        resource_range::<ImageNtHeaders32, _>(&cache)
            .or_else(|| resource_range::<ImageNtHeaders64, _>(&cache))
    };
    match resource {
        Some((offset, size)) if size as usize >= LOADER_TABLE_LEN => {
            parse_loader_table(&read_at(reader, offset, LOADER_TABLE_LEN, FORMAT)?)
        }
        _ => Ok(None),
    }
}

/// Finds the file offset and size of the loader table resource.
fn resource_range<'data, Pe: ImageNtHeaders, R: ReadRef<'data>>(data: R) -> Option<(u64, u32)> {
    let pe = PeFile::<Pe, R>::parse(data).ok()?;
    let sections = pe.section_table();
    let resources = pe
        .data_directories()
        .resource_directory(data, &sections)
        .ok()??;

    let rcdata = find_subtable(resources, &resources.root().ok()?, RT_RCDATA)?;
    let loader = find_subtable(resources, &rcdata, LOADER_RESOURCE_ID)?;
    // The first (normally only) language variant holds the data.
    let data_entry = loader.entries.first()?.data(resources).ok()?.data()?;

    let (offset, available) = sections.pe_file_range_at(data_entry.offset_to_data.get(LE))?;
    Some((u64::from(offset), data_entry.size.get(LE).min(available)))
}

fn find_subtable<'data>(
    resources: ResourceDirectory<'data>,
    table: &ResourceDirectoryTable<'data>,
    id: u16,
) -> Option<ResourceDirectoryTable<'data>> {
    table
        .entries
        .iter()
        .find(
            |entry| matches!(entry.name_or_id(), ResourceNameOrId::Id(entry_id) if entry_id == id),
        )?
        .data(resources)
        .ok()?
        .table()
}

fn parse_loader_table(table: &[u8]) -> Result<Option<LoaderTable>> {
    let mut fields = ByteReader::new(table, FORMAT);
    let magic = fields.bytes(12)?;
    if !LOADER_MAGICS.iter().any(|known| known.as_slice() == magic) {
        return Ok(None);
    }
    let revision = fields.u32()?;
    fields.skip(4)?; // total size
    fields.skip(4 + 4 + 4)?; // embedded setup exe offset, size and CRC
    let header_offset = u64::from(fields.u32()?);
    let data_offset = u64::from(fields.u32()?);
    let expected_crc = fields.u32()?;

    if crc32fast::hash(&table[..LOADER_TABLE_CRC_OFFSET]) != expected_crc {
        return Err(Error::malformed(FORMAT, "loader table checksum mismatch"));
    }
    if revision != SUPPORTED_REVISION {
        return Err(Error::unsupported(
            FORMAT,
            format!("loader table revision {revision}"),
        ));
    }
    Ok(Some(LoaderTable {
        header_offset,
        data_offset,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn loader_table(revision: u32) -> Vec<u8> {
        let mut table = LOADER_MAGICS[0].to_vec();
        for value in [revision, 30_000_000, 0, 0, 0, 751_376, 830_000] {
            table.extend(value.to_le_bytes());
        }
        table.extend(crc32fast::hash(&table).to_le_bytes());
        table
    }

    #[test]
    fn parses_a_valid_table() -> Result<()> {
        let table = parse_loader_table(&loader_table(1))?;
        assert_eq!(
            table,
            Some(LoaderTable {
                header_offset: 751_376,
                data_offset: 830_000
            })
        );
        Ok(())
    }

    #[test]
    fn rejects_bad_checksums_and_revisions() {
        let mut corrupted = loader_table(1);
        corrupted[30] ^= 1;
        assert!(matches!(
            parse_loader_table(&corrupted),
            Err(Error::Malformed { .. })
        ));
        assert!(matches!(
            parse_loader_table(&loader_table(2)),
            Err(Error::Unsupported { .. })
        ));
    }

    #[test]
    fn other_files_have_no_loader_table() -> Result<()> {
        assert_eq!(parse_loader_table(&[0; LOADER_TABLE_LEN])?, None);
        assert_eq!(
            find_loader_table(&mut Cursor::new(b"MZ not really a PE".to_vec()))?,
            None
        );
        Ok(())
    }
}
