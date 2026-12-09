//! Reading file contents out of compressed chunks.
//!
//! A chunk starts with the magic `zlb\x1A`, followed by `chunk_size` bytes of
//! compressed data:
//! - LZMA1: five property bytes, then the stream (no size, maybe no end marker);
//! - LZMA2: one dictionary-size byte, then the stream.
//!
//! Each chunk is decompressed once, front to back, and the files inside it are
//! cut out in order. Every file is checked against its SHA-1 or SHA-256 hash
//! before it is handed to the caller.

use std::io::{self, Read, Seek, SeekFrom};

use lzma_rust2::{Lzma2Reader, LzmaReader};
use sha1::{Digest, Sha1};
use sha2::Sha256;

use super::Compression;
use super::call_filter::decode_call_instructions;
use super::data::{Checksum, DataEntry, DataFlag};
use crate::{Error, InstallerFormat, Result};

const FORMAT: InstallerFormat = InstallerFormat::InnoSetup;

const CHUNK_MAGIC: &[u8; 4] = b"zlb\x1A";

/// Reads the contents of the data entries in `indices`, calling `visit` with
/// each entry's index and verified contents.
///
/// `data_offset` is where the installer's chunk area starts. Entries are read
/// in storage order, whatever the order of `indices`.
pub(super) fn read_entries(
    reader: &mut (impl Read + Seek),
    data_offset: u64,
    compression: Compression,
    entries: &[DataEntry],
    indices: impl IntoIterator<Item = usize>,
    mut visit: impl FnMut(usize, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut indices: Vec<usize> = indices.into_iter().collect();
    indices.sort_by_key(|&index| (entries[index].chunk_offset, entries[index].file_offset));

    // Each run decompresses one chunk from its start and reads the entries in
    // it. A new run starts at the next chunk, or when an entry overlaps the
    // previous one (two entries sharing data), which needs a fresh pass.
    let mut remaining = indices.as_slice();
    while let Some(&first) = remaining.first() {
        let mut chunk = ChunkStream::open(reader, data_offset, &entries[first], compression)?;
        while let Some(&index) = remaining.first() {
            let entry = &entries[index];
            if entry.chunk_offset != chunk.chunk_offset || entry.file_offset < chunk.position {
                break;
            }
            let contents = chunk.read_entry(entry, index)?;
            visit(index, &contents)?;
            remaining = &remaining[1..];
        }
    }
    Ok(())
}

/// The decompressed contents of one chunk.
struct ChunkStream<'a> {
    chunk_offset: u64,
    decoder: Box<dyn Read + 'a>,
    /// Position in the decompressed chunk.
    position: u64,
}

impl<'a> ChunkStream<'a> {
    fn open(
        reader: &'a mut (impl Read + Seek),
        data_offset: u64,
        entry: &DataEntry,
        compression: Compression,
    ) -> Result<Self> {
        if entry.has(DataFlag::ChunkEncrypted) {
            return Err(Error::unsupported(FORMAT, "encrypted files"));
        }
        reader.seek(SeekFrom::Start(data_offset + entry.chunk_offset))?;
        let mut magic = [0; 4];
        reader.read_exact(&mut magic)?;
        if &magic != CHUNK_MAGIC {
            let detail = format!("no chunk at data offset {}", entry.chunk_offset);
            return Err(Error::malformed(FORMAT, detail));
        }

        let compressed = reader.take(entry.chunk_size);
        let compression = if entry.has(DataFlag::ChunkCompressed) {
            compression
        } else {
            Compression::Stored
        };
        Ok(Self {
            chunk_offset: entry.chunk_offset,
            decoder: decoder(compressed, compression)?,
            position: 0,
        })
    }

    /// Reads and verifies the contents of `entry`, which must not start before
    /// the current position.
    fn read_entry(&mut self, entry: &DataEntry, index: usize) -> Result<Vec<u8>> {
        self.skip_to(entry.file_offset)?;
        let mut contents = self.read_exact_vec(entry.file_size)?;
        if entry.has(DataFlag::CallInstructionOptimized) {
            decode_call_instructions(&mut contents);
        }
        verify_checksum(&contents, &entry.checksum, index)?;
        Ok(contents)
    }

    fn skip_to(&mut self, offset: u64) -> Result<()> {
        let gap = offset - self.position;
        let skipped = io::copy(&mut (&mut self.decoder).take(gap), &mut io::sink())?;
        self.position += skipped;
        if skipped != gap {
            return Err(Error::malformed(
                FORMAT,
                "file starts past the end of its chunk",
            ));
        }
        Ok(())
    }

    fn read_exact_vec(&mut self, len: u64) -> Result<Vec<u8>> {
        let mut contents = Vec::new();
        (&mut self.decoder)
            .take(len)
            .read_to_end(&mut contents)
            .map_err(decode_error)?;
        self.position += contents.len() as u64;
        if contents.len() as u64 != len {
            return Err(Error::malformed(FORMAT, "chunk ends inside a file"));
        }
        Ok(contents)
    }
}

/// Wraps the compressed chunk data in the matching decompressor.
fn decoder<'a>(
    mut compressed: impl Read + 'a,
    compression: Compression,
) -> Result<Box<dyn Read + 'a>> {
    match compression {
        Compression::Stored => Ok(Box::new(compressed)),
        Compression::Lzma1 => {
            let mut properties = [0; 5];
            compressed.read_exact(&mut properties)?;
            let dictionary_size =
                u32::from_le_bytes([properties[1], properties[2], properties[3], properties[4]]);
            let mut decoder = LzmaReader::new_with_props(
                compressed,
                u64::MAX,
                properties[0],
                dictionary_size,
                None,
            )
            .map_err(decode_error)?;
            decoder.set_relaxed_end_condition(true);
            Ok(Box::new(decoder))
        }
        Compression::Lzma2 => {
            let mut property = [0; 1];
            compressed.read_exact(&mut property)?;
            let dictionary_size = lzma2_dictionary_size(property[0])?;
            Ok(Box::new(Lzma2Reader::new(
                compressed,
                dictionary_size,
                None,
            )))
        }
        Compression::Zlib | Compression::Bzip2 => Err(Error::unsupported(
            FORMAT,
            format!("{compression:?} compression"),
        )),
    }
}

/// Decodes the LZMA2 dictionary-size property byte.
fn lzma2_dictionary_size(property: u8) -> Result<u32> {
    match property {
        0..40 => Ok((2 | u32::from(property & 1)) << (property / 2 + 11)),
        40 => Ok(u32::MAX),
        _ => Err(Error::malformed(
            FORMAT,
            format!("invalid LZMA2 dictionary size {property}"),
        )),
    }
}

fn verify_checksum(contents: &[u8], expected: &Checksum, index: usize) -> Result<()> {
    let matches = match expected {
        Checksum::Sha1(hash) => Sha1::digest(contents).as_slice() == hash,
        Checksum::Sha256(hash) => Sha256::digest(contents).as_slice() == hash,
    };
    if !matches {
        return Err(Error::malformed(
            FORMAT,
            format!("checksum mismatch for data entry {index}"),
        ));
    }
    Ok(())
}

/// Reports decompression failures as malformed data, keeping real I/O errors.
fn decode_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::UnexpectedEof => {
            Error::malformed(FORMAT, format!("corrupt compressed data: {error}"))
        }
        _ => Error::from(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inno::block::tests::lzma1_with_properties;
    use crate::test_support::sample_data;
    use std::io::Cursor;

    fn entry(chunk_offset: u64, chunk_size: u64, file_offset: u64, contents: &[u8]) -> DataEntry {
        DataEntry {
            chunk_offset,
            chunk_size,
            file_offset,
            file_size: contents.len() as u64,
            checksum: Checksum::Sha1(Sha1::digest(contents).into()),
            flags: vec![DataFlag::ChunkCompressed],
        }
    }

    /// Builds an installer data area holding one solid LZMA1 chunk with `files`.
    fn solid_chunk(prefix: &[u8], files: &[&[u8]]) -> (Vec<u8>, Vec<DataEntry>) {
        let stream = lzma1_with_properties(&files.concat());
        let mut data = prefix.to_vec();
        let chunk_offset = data.len() as u64;
        data.extend(CHUNK_MAGIC);
        data.extend(&stream);

        let mut file_offset = 0;
        let entries = files
            .iter()
            .map(|contents| {
                let entry = entry(chunk_offset, stream.len() as u64, file_offset, contents);
                file_offset += contents.len() as u64;
                entry
            })
            .collect();
        (data, entries)
    }

    #[test]
    fn reads_files_from_a_solid_chunk_in_storage_order() -> Result<()> {
        let first = sample_data(50_000);
        let second = b"second file".to_vec();
        let (data, entries) = solid_chunk(b"setup.exe stub", &[&first, &second]);

        let mut seen = Vec::new();
        read_entries(
            &mut Cursor::new(data),
            0,
            Compression::Lzma1,
            &entries,
            [1, 0],
            |index, contents| {
                seen.push((index, contents.to_vec()));
                Ok(())
            },
        )?;
        assert_eq!(seen, [(0, first), (1, second)]);
        Ok(())
    }

    #[test]
    fn rejects_contents_that_fail_their_checksum() {
        let (data, mut entries) = solid_chunk(b"", &[b"payload"]);
        entries[0].checksum = Checksum::Sha1([0; 20]);
        let result = read_entries(
            &mut Cursor::new(data),
            0,
            Compression::Lzma1,
            &entries,
            [0],
            |_, _| Ok(()),
        );
        assert!(matches!(result, Err(Error::Malformed { .. })));
    }

    #[test]
    fn decodes_lzma2_dictionary_sizes() -> Result<()> {
        assert_eq!(lzma2_dictionary_size(0)?, 4 << 10);
        assert_eq!(lzma2_dictionary_size(1)?, 6 << 10);
        assert_eq!(lzma2_dictionary_size(18)?, 2 << 20);
        assert_eq!(lzma2_dictionary_size(40)?, u32::MAX);
        assert!(lzma2_dictionary_size(41).is_err());
        Ok(())
    }
}
