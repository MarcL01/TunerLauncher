//! Microsoft cabinet (`.cab`) archives.
//!
//! A cabinet holds one or more *folders*. Each folder is a single compressed
//! stream split into data blocks of at most 32 KiB, and every file is a span
//! of one folder's uncompressed stream. Windows Installer packages embed their
//! files this way, often thousands of files in one folder, so this reader
//! decompresses each folder exactly once, front to back, handing out files as
//! it passes them.
//!
//! Supported: stored and MSZIP folders in single-volume cabinets.
//! Not supported (reported as [`Error::Unsupported`]): Quantum and LZX
//! compression, and cabinet sets that span several files.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

use crate::binary::{ByteReader, read_at};
use crate::output::OutputDir;
use crate::{Entry, Error, ExtractSummary, Installer, InstallerFormat, Result};

/// Leading bytes of every cabinet.
pub const MAGIC: &[u8] = b"MSCF";

const FORMAT: InstallerFormat = InstallerFormat::Cabinet;

/// Length of the fixed part of the cabinet header.
const HEADER_LEN: usize = 36;
/// Length of a data block header, excluding per-block reserved bytes.
const BLOCK_HEADER_LEN: usize = 8;

const FLAG_PREVIOUS_CABINET: u16 = 0x1;
const FLAG_NEXT_CABINET: u16 = 0x2;
const FLAG_RESERVE_PRESENT: u16 = 0x4;

/// File attribute meaning the name is UTF-8 rather than the system code page.
const ATTRIBUTE_NAME_IS_UTF8: u16 = 0x80;

/// The compression method used by a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// Blocks are stored as-is.
    None,
    /// Each block is a `CK`-prefixed deflate stream sharing a 32 KiB window.
    MsZip,
    /// Quantum compression (not supported).
    Quantum,
    /// LZX compression (not supported).
    Lzx,
    /// An unknown compression type.
    Unknown(u16),
}

impl Compression {
    fn from_type(compression_type: u16) -> Self {
        match compression_type & 0x000F {
            0 => Self::None,
            1 => Self::MsZip,
            2 => Self::Quantum,
            3 => Self::Lzx,
            _ => Self::Unknown(compression_type),
        }
    }
}

/// A file stored in a cabinet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CabFile {
    /// The file's name, as stored (Windows separators).
    pub name: String,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Index of the folder holding the file's data.
    pub folder: usize,
    /// DOS file attributes.
    pub attributes: u16,
    /// Offset of the file's data in the folder's uncompressed stream.
    offset_in_folder: u64,
}

/// A folder: one compressed stream made of consecutive data blocks.
#[derive(Debug, Clone)]
struct Folder {
    first_block_offset: u64,
    block_count: u16,
    compression: Compression,
}

/// A cabinet archive read from any seekable stream.
pub struct Cabinet<R> {
    reader: R,
    folders: Vec<Folder>,
    files: Vec<CabFile>,
    block_reserve_len: usize,
}

impl Cabinet<BufReader<File>> {
    /// Opens the cabinet at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(BufReader::new(File::open(path)?))
    }
}

impl<R: Read + Seek> Cabinet<R> {
    /// Reads the folder and file tables of the cabinet starting at the
    /// beginning of `reader`.
    pub fn new(mut reader: R) -> Result<Self> {
        let header = read_at(&mut reader, 0, HEADER_LEN, FORMAT)?;
        let mut header = ByteReader::new(&header, FORMAT);
        if header.bytes(4)? != MAGIC {
            return Err(Error::malformed(FORMAT, "missing MSCF signature"));
        }
        header.skip(4)?; // reserved
        let _cabinet_size = header.u32()?;
        header.skip(4)?; // reserved
        let files_offset = u64::from(header.u32()?);
        header.skip(4)?; // reserved
        let _version = header.u16()?;
        let folder_count = usize::from(header.u16()?);
        let file_count = usize::from(header.u16()?);
        let flags = header.u16()?;

        if flags & (FLAG_PREVIOUS_CABINET | FLAG_NEXT_CABINET) != 0 {
            return Err(Error::unsupported(
                FORMAT,
                "cabinets spanning several files",
            ));
        }

        let mut folders_offset = HEADER_LEN as u64;
        let (mut folder_reserve_len, mut block_reserve_len) = (0, 0);
        if flags & FLAG_RESERVE_PRESENT != 0 {
            let reserve = read_at(&mut reader, folders_offset, 4, FORMAT)?;
            let mut reserve = ByteReader::new(&reserve, FORMAT);
            let header_reserve_len = u64::from(reserve.u16()?);
            folder_reserve_len = usize::from(reserve.u8()?);
            block_reserve_len = usize::from(reserve.u8()?);
            folders_offset += 4 + header_reserve_len;
        }

        let folder_entry_len = 8 + folder_reserve_len;
        let folder_table = read_at(
            &mut reader,
            folders_offset,
            folder_count * folder_entry_len,
            FORMAT,
        )?;
        let folders = parse_folders(&folder_table, folder_count, folder_reserve_len)?;

        // The file table runs up to the first data block.
        let files_end = match folders.iter().map(|folder| folder.first_block_offset).min() {
            Some(offset) => offset,
            None => reader.seek(SeekFrom::End(0))?,
        };
        let files_len = files_end
            .checked_sub(files_offset)
            .ok_or_else(|| Error::malformed(FORMAT, "file table overlaps the data blocks"))?;
        let file_table = read_at(&mut reader, files_offset, files_len as usize, FORMAT)?;
        let files = parse_files(&file_table, file_count, folders.len())?;

        Ok(Self {
            reader,
            folders,
            files,
            block_reserve_len,
        })
    }

    /// The files in the cabinet, in table order.
    pub fn files(&self) -> &[CabFile] {
        &self.files
    }

    /// The compression method of each folder.
    pub fn folder_compression(&self) -> Vec<Compression> {
        self.folders
            .iter()
            .map(|folder| folder.compression)
            .collect()
    }

    /// Calls `visit` with every file and a reader over its contents.
    ///
    /// Files are visited in storage order, which keeps decompression to one
    /// pass per folder. The visitor does not have to consume the reader.
    pub fn for_each_file(
        &mut self,
        mut visit: impl FnMut(&CabFile, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        for (index, folder) in self.folders.iter().enumerate() {
            let mut files: Vec<&CabFile> = self
                .files
                .iter()
                .filter(|file| file.folder == index)
                .collect();
            if files.is_empty() {
                continue;
            }
            files.sort_by_key(|file| file.offset_in_folder);

            let mut stream = FolderStream::new(&mut self.reader, folder, self.block_reserve_len)?;
            for file in files {
                if file.offset_in_folder < stream.position {
                    // Two entries share data: start the folder over.
                    stream.rewind();
                }
                stream.skip_to(file.offset_in_folder)?;

                let mut contents = (&mut stream).take(file.size);
                visit(file, &mut contents)?;
                io::copy(&mut contents, &mut io::sink())?;
                if contents.limit() != 0 {
                    let detail = format!("folder data ends inside {:?}", file.name);
                    return Err(Error::malformed(FORMAT, detail));
                }
            }
        }
        Ok(())
    }
}

impl<R: Read + Seek> Installer for Cabinet<R> {
    fn format(&self) -> InstallerFormat {
        FORMAT
    }

    fn entries(&self) -> Vec<Entry> {
        self.files
            .iter()
            .map(|file| Entry {
                path: file.name.replace('\\', "/"),
                size: file.size,
            })
            .collect()
    }

    fn extract_all(&mut self, destination: &Path) -> Result<ExtractSummary> {
        let mut output = OutputDir::create(destination)?;
        self.for_each_file(|file, contents| output.write(&file.name, contents))?;
        Ok(output.finish())
    }
}

fn parse_folders(table: &[u8], count: usize, reserve_len: usize) -> Result<Vec<Folder>> {
    let mut entries = ByteReader::new(table, FORMAT);
    (0..count)
        .map(|_| {
            let first_block_offset = u64::from(entries.u32()?);
            let block_count = entries.u16()?;
            let compression = Compression::from_type(entries.u16()?);
            entries.skip(reserve_len)?;
            Ok(Folder {
                first_block_offset,
                block_count,
                compression,
            })
        })
        .collect()
}

fn parse_files(table: &[u8], count: usize, folder_count: usize) -> Result<Vec<CabFile>> {
    let mut entries = ByteReader::new(table, FORMAT);
    (0..count)
        .map(|_| {
            let size = u64::from(entries.u32()?);
            let offset_in_folder = u64::from(entries.u32()?);
            let folder = usize::from(entries.u16()?);
            let _date_time = entries.u32()?;
            let attributes = entries.u16()?;
            let name = decode_name(entries.c_string()?, attributes);

            if folder >= folder_count {
                // Indices 0xFFFD..=0xFFFF mark files continued across cabinets.
                let detail = format!("{name:?} refers to folder {folder}");
                return Err(Error::unsupported(FORMAT, detail));
            }
            Ok(CabFile {
                name,
                size,
                folder,
                attributes,
                offset_in_folder,
            })
        })
        .collect()
}

/// Decodes a file name: UTF-8 when flagged, otherwise treated as Latin-1.
fn decode_name(bytes: &[u8], attributes: u16) -> String {
    if attributes & ATTRIBUTE_NAME_IS_UTF8 != 0 {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        bytes.iter().map(|&byte| char::from(byte)).collect()
    }
}

/// The uncompressed contents of one folder, read block by block.
struct FolderStream<'a, R> {
    reader: &'a mut R,
    folder: &'a Folder,
    block_reserve_len: usize,
    /// Offset of the next data block in the cabinet.
    next_block_offset: u64,
    blocks_read: u16,
    mszip: MsZipDecoder,
    /// The current block's uncompressed data and how much of it was consumed.
    block: Vec<u8>,
    block_consumed: usize,
    /// Position in the folder's uncompressed stream.
    position: u64,
}

impl<'a, R: Read + Seek> FolderStream<'a, R> {
    fn new(reader: &'a mut R, folder: &'a Folder, block_reserve_len: usize) -> Result<Self> {
        if !matches!(folder.compression, Compression::None | Compression::MsZip) {
            let detail = format!("{:?} compression", folder.compression);
            return Err(Error::unsupported(FORMAT, detail));
        }
        Ok(Self {
            reader,
            folder,
            block_reserve_len,
            next_block_offset: folder.first_block_offset,
            blocks_read: 0,
            mszip: MsZipDecoder::default(),
            block: Vec::new(),
            block_consumed: 0,
            position: 0,
        })
    }

    /// Goes back to the start of the folder.
    fn rewind(&mut self) {
        self.next_block_offset = self.folder.first_block_offset;
        self.blocks_read = 0;
        self.mszip = MsZipDecoder::default();
        self.block.clear();
        self.block_consumed = 0;
        self.position = 0;
    }

    /// Discards data up to `offset` in the uncompressed stream.
    fn skip_to(&mut self, offset: u64) -> Result<()> {
        let gap = offset - self.position;
        let skipped = io::copy(&mut self.take(gap), &mut io::sink())?;
        if skipped != gap {
            return Err(Error::malformed(
                FORMAT,
                "a file starts past the end of its folder",
            ));
        }
        Ok(())
    }

    /// Decodes the next data block into `self.block`. Returns `false` at the end of the folder.
    fn load_next_block(&mut self) -> Result<bool> {
        if self.blocks_read == self.folder.block_count {
            return Ok(false);
        }
        let header_len = BLOCK_HEADER_LEN + self.block_reserve_len;
        let header = read_at(self.reader, self.next_block_offset, header_len, FORMAT)?;
        let mut header = ByteReader::new(&header, FORMAT);
        let stored_checksum = header.u32()?;
        let compressed_len = header.u16()?;
        let uncompressed_len = header.u16()?;

        let data_offset = self.next_block_offset + header_len as u64;
        let data = read_at(
            self.reader,
            data_offset,
            usize::from(compressed_len),
            FORMAT,
        )?;
        if stored_checksum != 0
            && stored_checksum != block_checksum(&data, compressed_len, uncompressed_len)
        {
            let detail = format!("checksum mismatch in data block {}", self.blocks_read);
            return Err(Error::malformed(FORMAT, detail));
        }

        self.block.clear();
        match self.folder.compression {
            Compression::MsZip => {
                let decoded = self.mszip.decode(&data, usize::from(uncompressed_len))?;
                self.block.extend_from_slice(decoded);
            }
            _ => {
                if compressed_len != uncompressed_len {
                    return Err(Error::malformed(FORMAT, "stored block sizes differ"));
                }
                self.block.extend_from_slice(&data);
            }
        }
        self.block_consumed = 0;
        self.blocks_read += 1;
        self.next_block_offset = data_offset + u64::from(compressed_len);
        Ok(true)
    }
}

impl<R: Read + Seek> Read for FolderStream<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.block_consumed == self.block.len() {
            if !self.load_next_block()? {
                return Ok(0);
            }
        }
        let available = &self.block[self.block_consumed..];
        let len = available.len().min(buffer.len());
        buffer[..len].copy_from_slice(&available[..len]);
        self.block_consumed += len;
        self.position += len as u64;
        Ok(len)
    }
}

/// Size of the deflate history window shared between MSZIP blocks.
const MSZIP_WINDOW_LEN: usize = 32 * 1024;

/// Decodes MSZIP blocks: deflate data where each block may refer back to the
/// previous block's output.
#[derive(Default)]
struct MsZipDecoder {
    /// Up to [`MSZIP_WINDOW_LEN`] bytes of history, followed by the latest block.
    window: Vec<u8>,
}

impl MsZipDecoder {
    fn decode(&mut self, block: &[u8], uncompressed_len: usize) -> Result<&[u8]> {
        let deflate = block
            .strip_prefix(b"CK")
            .ok_or_else(|| Error::malformed(FORMAT, "MSZIP block without CK signature"))?;

        let history_start = self.window.len().saturating_sub(MSZIP_WINDOW_LEN);
        self.window.drain(..history_start);
        let block_start = self.window.len();
        self.window.resize(block_start + uncompressed_len, 0);

        // The whole window is passed as the output buffer so that matches can
        // reach back into the history. Blocks written by some encoders don't
        // set the final-block bit, so running out of input is also accepted.
        let flags = inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF
            | inflate_flags::TINFL_FLAG_HAS_MORE_INPUT;
        let (status, _, written) = decompress(
            &mut DecompressorOxide::new(),
            deflate,
            &mut self.window,
            block_start,
            flags,
        );

        let finished = matches!(status, TINFLStatus::Done | TINFLStatus::NeedsMoreInput);
        if !finished || written != uncompressed_len {
            let detail =
                format!("deflate error ({status:?}, {written} of {uncompressed_len} bytes)");
            return Err(Error::malformed(FORMAT, detail));
        }
        Ok(&self.window[block_start..])
    }
}

/// The cabinet data block checksum: an XOR of the data as little-endian
/// words, folded with the block's two size fields.
fn block_checksum(data: &[u8], compressed_len: u16, uncompressed_len: u16) -> u32 {
    let (words, tail) = data.as_chunks::<4>();
    let checksum = words
        .iter()
        .fold(0, |checksum, &word| checksum ^ u32::from_le_bytes(word));
    // Leftover bytes are combined most-significant first.
    let tail = tail
        .iter()
        .fold(0, |tail, &byte| (tail << 8) | u32::from(byte));
    checksum ^ tail ^ (u32::from(compressed_len) | u32::from(uncompressed_len) << 16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{build_cabinet, sample_data};
    use std::io::Cursor;

    #[test]
    fn reads_stored_and_mszip_folders() -> Result<()> {
        let large = sample_data(200_000);
        let bytes = build_cabinet(&[
            (
                cab::CompressionType::MsZip,
                &[("NSP.exe", &large), (r"sub\readme.txt", b"hello")],
            ),
            (cab::CompressionType::None, &[("plain.bin", b"stored data")]),
        ]);
        let mut cabinet = Cabinet::new(Cursor::new(bytes))?;
        assert_eq!(
            cabinet.folder_compression(),
            [Compression::MsZip, Compression::None]
        );

        let mut seen = Vec::new();
        cabinet.for_each_file(|file, contents| {
            let mut data = Vec::new();
            contents.read_to_end(&mut data)?;
            seen.push((file.name.clone(), data));
            Ok(())
        })?;
        assert_eq!(
            seen,
            [
                ("NSP.exe".to_owned(), large),
                (r"sub\readme.txt".to_owned(), b"hello".to_vec()),
                ("plain.bin".to_owned(), b"stored data".to_vec()),
            ]
        );
        Ok(())
    }

    #[test]
    fn visitors_may_skip_files() -> Result<()> {
        let bytes = build_cabinet(&[(
            cab::CompressionType::MsZip,
            &[("a", &sample_data(70_000)), ("b", b"second")],
        )]);
        let mut cabinet = Cabinet::new(Cursor::new(bytes))?;
        let mut last = Vec::new();
        cabinet.for_each_file(|file, contents| {
            if file.name == "b" {
                contents.read_to_end(&mut last)?;
            }
            Ok(())
        })?;
        assert_eq!(last, b"second");
        Ok(())
    }

    #[test]
    fn detects_corrupted_blocks() -> Result<()> {
        let mut bytes = build_cabinet(&[(cab::CompressionType::None, &[("a", b"abcdefgh")])]);
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        let mut cabinet = Cabinet::new(Cursor::new(bytes))?;
        let result = cabinet.for_each_file(|_, contents| {
            io::copy(contents, &mut io::sink())?;
            Ok(())
        });
        assert!(matches!(result, Err(Error::Malformed { .. })));
        Ok(())
    }

    #[test]
    fn checksum_matches_the_specification_example() {
        let data = b"#include <stdio.h>\r\n\r\nvoid main(void)\r\n{\r\n    \
            printf(\"Hello, world!\\n\");\r\n}\r\n#include <stdio.h>\r\n\r\n\
            void main(void)\r\n{\r\n    printf(\"Welcome!\\n\");\r\n}\r\n\r\n";
        assert_eq!(data.len(), 0x97);
        assert_eq!(block_checksum(data, 0x97, 0x97), 0x30A6_5ABD);
    }
}
