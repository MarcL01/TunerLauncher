//! Advanced Installer bootstrappers.
//!
//! An Advanced Installer setup `.exe` is a small native launcher with the
//! installer payloads (MSIs, prerequisite installers, 7z archives, …) appended
//! to it. A table at the end of the file describes the payloads:
//!
//! ```text
//! launcher executable
//! payload data …
//! entry records                    table_start .. table_end
//! trailer (16 bytes)               0, table_end, entry count, unknown
//! footer (48 bytes)                table_end, table_start, payload_start,
//!                                  32-character build id, unknown
//! "ADVINSTSFX"
//! padding and Authenticode signature
//! ```
//!
//! Each entry record is six `u32` values followed by the entry's UTF-16LE name:
//! two unknown values, flags, size, offset, and name length in UTF-16 units.
//! When [`OBFUSCATED_FLAG`] is set, the first [`OBFUSCATED_LEN`] bytes of the
//! payload are XORed with `0xFF`.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use crate::binary::{ByteReader, read_at, utf16le_to_string};
use crate::output::OutputDir;
use crate::{Entry, Error, ExtractSummary, Installer, InstallerFormat, Result};

/// Marker that follows the payload table.
pub const MAGIC: &[u8] = b"ADVINSTSFX";

/// Entry flag meaning the start of the payload is obfuscated.
const OBFUSCATED_FLAG: u32 = 0x2;

/// Number of leading payload bytes covered by the obfuscation.
const OBFUSCATED_LEN: u64 = 0x200;

const FOOTER_LEN: usize = 48;
const TRAILER_LEN: usize = 16;

/// How far from the end of the file to search for [`MAGIC`]. Only the
/// Authenticode signature follows it, which is far smaller than this.
const SEARCH_WINDOW: u64 = 1 << 20;

const FORMAT: InstallerFormat = InstallerFormat::AdvancedInstaller;

/// An Advanced Installer bootstrapper and the payloads it carries.
pub struct Bundle<R> {
    reader: R,
    build_id: String,
    entries: Vec<BundleEntry>,
}

/// A payload stored in an Advanced Installer bootstrapper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleEntry {
    /// The payload's name, as stored (Windows separators).
    pub name: String,
    /// Offset of the payload from the start of the bootstrapper.
    pub offset: u64,
    /// Size of the payload in bytes.
    pub size: u64,
    /// Whether the start of the payload is obfuscated.
    pub obfuscated: bool,
}

impl Bundle<BufReader<File>> {
    /// Opens the bootstrapper at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(BufReader::new(File::open(path)?))
    }
}

impl<R: Read + Seek> Bundle<R> {
    /// Reads the payload table of a bootstrapper.
    pub fn new(mut reader: R) -> Result<Self> {
        let file_len = reader.seek(SeekFrom::End(0))?;
        let footer_offset = find_footer(&mut reader, file_len)?
            .ok_or_else(|| Error::malformed(FORMAT, "no ADVINSTSFX footer found"))?;

        let footer = read_at(&mut reader, footer_offset, FOOTER_LEN, FORMAT)?;
        let mut fields = ByteReader::new(&footer, FORMAT);
        let table_end = u64::from(fields.u32()?);
        let table_start = u64::from(fields.u32()?);
        let _payload_start = fields.u32()?;
        let build_id = String::from_utf8_lossy(fields.bytes(32)?)
            .trim_end_matches('\0')
            .to_owned();

        if table_start > table_end || table_end + TRAILER_LEN as u64 > footer_offset {
            return Err(Error::malformed(
                FORMAT,
                "payload table bounds are inconsistent",
            ));
        }

        let trailer = read_at(&mut reader, table_end, TRAILER_LEN, FORMAT)?;
        let mut trailer = ByteReader::new(&trailer, FORMAT);
        let _reserved = trailer.u32()?;
        if u64::from(trailer.u32()?) != table_end {
            return Err(Error::malformed(
                FORMAT,
                "trailer does not point back at the table",
            ));
        }
        let entry_count = trailer.u32()?;

        let table_len = usize::try_from(table_end - table_start)
            .map_err(|_| Error::malformed(FORMAT, "payload table is too large"))?;
        let table = read_at(&mut reader, table_start, table_len, FORMAT)?;
        let entries = parse_entries(&table, entry_count, file_len)?;

        Ok(Self {
            reader,
            build_id,
            entries,
        })
    }

    /// The 32-character build identifier stored in the footer.
    pub fn build_id(&self) -> &str {
        &self.build_id
    }

    /// The payloads, in table order.
    pub fn bundle_entries(&self) -> &[BundleEntry] {
        &self.entries
    }

    /// Returns a reader over the (de-obfuscated) contents of `entry`.
    pub fn entry_reader(&mut self, entry: &BundleEntry) -> Result<impl Read + '_> {
        self.reader.seek(SeekFrom::Start(entry.offset))?;
        let obfuscated_len = if entry.obfuscated { OBFUSCATED_LEN } else { 0 };
        Ok(Deobfuscate {
            inner: (&mut self.reader).take(entry.size),
            position: 0,
            obfuscated_len,
        })
    }
}

impl<R: Read + Seek> Installer for Bundle<R> {
    fn format(&self) -> InstallerFormat {
        FORMAT
    }

    fn entries(&self) -> Vec<Entry> {
        self.entries
            .iter()
            .map(|entry| Entry {
                path: entry.name.replace('\\', "/"),
                size: entry.size,
            })
            .collect()
    }

    fn extract_all(&mut self, destination: &Path) -> Result<ExtractSummary> {
        let mut output = OutputDir::create(destination)?;
        for entry in self.entries.clone() {
            let mut contents = self.entry_reader(&entry)?;
            output.write(&entry.name, &mut contents)?;
        }
        Ok(output.finish())
    }
}

/// Returns whether `reader` ends with an Advanced Installer payload table.
pub(crate) fn has_bundle_footer(reader: &mut (impl Read + Seek)) -> Result<bool> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    Ok(find_footer(reader, file_len)?.is_some())
}

/// Finds the offset of the 48-byte footer that precedes the last [`MAGIC`].
fn find_footer(reader: &mut (impl Read + Seek), file_len: u64) -> Result<Option<u64>> {
    let window_start = file_len.saturating_sub(SEARCH_WINDOW);
    let window = read_at(
        reader,
        window_start,
        (file_len - window_start) as usize,
        FORMAT,
    )?;
    let magic_offset = window
        .windows(MAGIC.len())
        .rposition(|candidate| candidate == MAGIC);
    Ok(magic_offset
        .map(|offset| window_start + offset as u64)
        .filter(|&offset| offset >= FOOTER_LEN as u64)
        .map(|offset| offset - FOOTER_LEN as u64))
}

/// Parses `count` entry records that must fill `table` exactly.
fn parse_entries(table: &[u8], count: u32, file_len: u64) -> Result<Vec<BundleEntry>> {
    let mut records = ByteReader::new(table, FORMAT);
    let mut entries = Vec::new();
    for _ in 0..count {
        let _unknown = records.bytes(8)?;
        let flags = records.u32()?;
        let size = u64::from(records.u32()?);
        let offset = u64::from(records.u32()?);
        let name_units = records.u32()? as usize;
        let name = utf16le_to_string(records.bytes(name_units * 2)?);

        if offset + size > file_len {
            return Err(Error::malformed(
                FORMAT,
                format!("payload {name:?} extends past the end"),
            ));
        }
        entries.push(BundleEntry {
            name,
            offset,
            size,
            obfuscated: flags & OBFUSCATED_FLAG != 0,
        });
    }
    if records.remaining() != 0 {
        return Err(Error::malformed(
            FORMAT,
            "entry count does not match the table size",
        ));
    }
    Ok(entries)
}

/// Undoes the XOR applied to the first `obfuscated_len` bytes of a payload.
struct Deobfuscate<R> {
    inner: R,
    position: u64,
    obfuscated_len: u64,
}

impl<R: Read> Read for Deobfuscate<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buffer)?;
        let still_obfuscated = self.obfuscated_len.saturating_sub(self.position);
        let to_flip = (still_obfuscated as usize).min(read);
        for byte in &mut buffer[..to_flip] {
            *byte ^= 0xFF;
        }
        self.position += read as u64;
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct Payload<'a> {
        name: &'a str,
        contents: &'a [u8],
        obfuscated: bool,
    }

    /// Builds a minimal bootstrapper with the given payloads.
    fn build_bundle(payloads: &[Payload<'_>]) -> Vec<u8> {
        let mut file = b"MZ fake launcher".to_vec();
        let payload_start = file.len() as u32;

        let mut records = Vec::new();
        for payload in payloads {
            let offset = file.len() as u32;
            file.extend(payload.contents.iter().enumerate().map(|(index, &byte)| {
                if payload.obfuscated && (index as u64) < OBFUSCATED_LEN {
                    byte ^ 0xFF
                } else {
                    byte
                }
            }));
            let name: Vec<u16> = payload.name.encode_utf16().collect();
            let flags = if payload.obfuscated {
                OBFUSCATED_FLAG
            } else {
                0
            };
            for value in [
                8,
                6,
                flags,
                payload.contents.len() as u32,
                offset,
                name.len() as u32,
            ] {
                records.extend(value.to_le_bytes());
            }
            records.extend(name.iter().flat_map(|unit| unit.to_le_bytes()));
        }

        let table_start = file.len() as u32;
        file.extend(records);
        let table_end = file.len() as u32;
        for value in [0, table_end, payloads.len() as u32, 100] {
            file.extend(value.to_le_bytes());
        }
        for value in [table_end, table_start, payload_start] {
            file.extend(value.to_le_bytes());
        }
        file.extend(b"F39A9A6FBE724609AC3DE6D8BFE49330");
        file.extend(8730_u32.to_le_bytes());
        file.extend(MAGIC);
        file.extend(b"\0fake signature");
        file
    }

    #[test]
    fn lists_and_extracts_payloads() -> Result<()> {
        let big: Vec<u8> = (0..1000_u32).map(|value| value as u8).collect();
        let bytes = build_bundle(&[
            Payload {
                name: r"1A352B1\FILES.7z",
                contents: &big,
                obfuscated: true,
            },
            Payload {
                name: "NSPSetup.msi",
                contents: b"plain msi",
                obfuscated: false,
            },
        ]);
        let mut bundle = Bundle::new(Cursor::new(bytes))?;

        assert_eq!(bundle.build_id(), "F39A9A6FBE724609AC3DE6D8BFE49330");
        assert_eq!(
            bundle.entries(),
            [
                Entry {
                    path: "1A352B1/FILES.7z".into(),
                    size: 1000
                },
                Entry {
                    path: "NSPSetup.msi".into(),
                    size: 9
                },
            ]
        );

        let directory = tempfile::tempdir()?;
        let summary = bundle.extract_all(directory.path())?;
        assert_eq!(summary.files_written, 2);
        assert_eq!(
            std::fs::read(directory.path().join("1A352B1/FILES.7z"))?,
            big
        );
        assert_eq!(
            std::fs::read(directory.path().join("NSPSetup.msi"))?,
            b"plain msi"
        );
        Ok(())
    }

    #[test]
    fn detects_the_footer() -> Result<()> {
        let bytes = build_bundle(&[Payload {
            name: "a",
            contents: b"a",
            obfuscated: false,
        }]);
        assert!(has_bundle_footer(&mut Cursor::new(bytes))?);
        assert!(!has_bundle_footer(&mut Cursor::new(
            b"MZ no footer here".to_vec()
        ))?);
        Ok(())
    }

    #[test]
    fn rejects_a_wrong_entry_count() {
        let mut bytes = build_bundle(&[Payload {
            name: "a",
            contents: b"a",
            obfuscated: false,
        }]);
        let magic = bytes.len() - MAGIC.len() - b"\0fake signature".len();
        let count_offset = magic - FOOTER_LEN - TRAILER_LEN + 8;
        bytes[count_offset] = 2;
        assert!(matches!(
            Bundle::new(Cursor::new(bytes)),
            Err(Error::Malformed { .. })
        ));
    }
}
