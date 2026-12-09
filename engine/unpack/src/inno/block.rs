//! The compressed blocks holding Inno Setup's setup records.
//!
//! A block starts with a 9-byte header: a CRC-32 of the next five bytes, the
//! stored size (`u32`) and a compressed flag (`u8`). The stored bytes are split
//! into chunks of up to 4096 bytes, each preceded by its own CRC-32. When the
//! compressed flag is set, the concatenated chunks are an LZMA1 stream: five
//! property bytes followed by the compressed data, without a size.

use std::io::Read;

use lzma_rust2::LzmaReader;

use crate::binary::ByteReader;
use crate::{Error, InstallerFormat, Result};

const FORMAT: InstallerFormat = InstallerFormat::InnoSetup;

const HEADER_LEN: usize = 9;
const CHUNK_DATA_LEN: usize = 4096;

/// Reads one block from `reader` and returns its decompressed contents.
pub(super) fn read_block(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut header = [0; HEADER_LEN];
    reader.read_exact(&mut header)?;
    let mut fields = ByteReader::new(&header, FORMAT);
    let header_crc = fields.u32()?;
    if crc32fast::hash(&header[4..]) != header_crc {
        return Err(Error::malformed(
            FORMAT,
            "setup block header checksum mismatch",
        ));
    }
    let stored_len = fields.u32()? as usize;
    let compressed = fields.u8()? != 0;

    let mut stored = vec![0; stored_len];
    reader.read_exact(&mut stored)?;
    let payload = verify_chunks(&stored)?;

    if compressed {
        decompress_lzma1(&payload)
    } else {
        Ok(payload)
    }
}

/// Checks each chunk's CRC-32 and returns the chunks' data concatenated.
fn verify_chunks(stored: &[u8]) -> Result<Vec<u8>> {
    let mut payload = Vec::with_capacity(stored.len());
    let mut chunks = ByteReader::new(stored, FORMAT);
    while chunks.remaining() > 0 {
        let expected_crc = chunks.u32()?;
        let data = chunks.bytes(chunks.remaining().min(CHUNK_DATA_LEN))?;
        if crc32fast::hash(data) != expected_crc {
            let detail = format!(
                "setup block chunk checksum mismatch at {}",
                chunks.position()
            );
            return Err(Error::malformed(FORMAT, detail));
        }
        payload.extend_from_slice(data);
    }
    Ok(payload)
}

fn decompress_lzma1(payload: &[u8]) -> Result<Vec<u8>> {
    let mut fields = ByteReader::new(payload, FORMAT);
    let properties = fields.u8()?;
    let dictionary_size = fields.u32()?;
    let compressed = fields.bytes(fields.remaining())?;

    let mut decoder =
        LzmaReader::new_with_props(compressed, u64::MAX, properties, dictionary_size, None)
            .map_err(|error| Error::malformed(FORMAT, format!("LZMA properties: {error}")))?;
    // Blocks may end without an end-of-stream marker.
    decoder.set_relaxed_end_condition(true);

    let mut contents = Vec::new();
    decoder
        .read_to_end(&mut contents)
        .map_err(|error| Error::malformed(FORMAT, format!("setup block LZMA data: {error}")))?;
    Ok(contents)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::test_support::sample_data;
    use std::io::Write;

    /// Compresses `data` as raw LZMA1 preceded by the five property bytes.
    pub(in crate::inno) fn lzma1_with_properties(data: &[u8]) -> Vec<u8> {
        let options = lzma_rust2::LzmaOptions::with_preset(6);
        let mut writer =
            lzma_rust2::LzmaWriter::new_no_header(Vec::new(), &options, true).expect("writer");
        let mut stream = vec![writer.props()];
        stream.extend(options.dict_size.to_le_bytes());
        writer.write_all(data).expect("compress");
        stream.extend(writer.finish().expect("finish"));
        stream
    }

    /// Frames `payload` as a block, splitting it into CRC-prefixed chunks.
    pub(in crate::inno) fn frame_block(payload: &[u8], compressed: bool) -> Vec<u8> {
        let mut stored = Vec::new();
        for chunk in payload.chunks(CHUNK_DATA_LEN) {
            stored.extend(crc32fast::hash(chunk).to_le_bytes());
            stored.extend_from_slice(chunk);
        }
        let mut header = (stored.len() as u32).to_le_bytes().to_vec();
        header.push(u8::from(compressed));

        let mut block = crc32fast::hash(&header).to_le_bytes().to_vec();
        block.extend(header);
        block.extend(stored);
        block
    }

    #[test]
    fn reads_compressed_and_stored_blocks() -> Result<()> {
        let contents = sample_data(20_000);
        let compressed = frame_block(&lzma1_with_properties(&contents), true);
        assert_eq!(read_block(&mut compressed.as_slice())?, contents);

        let stored = frame_block(b"plain records", false);
        assert_eq!(read_block(&mut stored.as_slice())?, b"plain records");
        Ok(())
    }

    #[test]
    fn reading_stops_at_the_end_of_the_block() -> Result<()> {
        let mut bytes = frame_block(b"first", false);
        bytes.extend(frame_block(b"second", false));
        let mut reader = bytes.as_slice();
        assert_eq!(read_block(&mut reader)?, b"first");
        assert_eq!(read_block(&mut reader)?, b"second");
        Ok(())
    }

    #[test]
    fn detects_corrupted_chunks() {
        let mut bytes = frame_block(&sample_data(5000), false);
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        assert!(matches!(
            read_block(&mut bytes.as_slice()),
            Err(Error::Malformed { .. })
        ));
    }
}
