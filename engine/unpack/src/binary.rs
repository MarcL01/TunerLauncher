//! Bounds-checked little-endian reading, in memory and from seekable streams.

use std::io::{self, Read, Seek, SeekFrom};

use crate::{Error, InstallerFormat, Result};

/// A cursor over a byte slice that reads little-endian values.
///
/// Every read is bounds-checked. Running out of data produces an
/// [`Error::Malformed`] tagged with the format being parsed, so callers can use
/// `?` without adding their own context.
#[derive(Debug, Clone)]
pub(crate) struct ByteReader<'a> {
    data: &'a [u8],
    position: usize,
    format: InstallerFormat,
}

impl<'a> ByteReader<'a> {
    /// Creates a reader positioned at the start of `data`.
    pub(crate) fn new(data: &'a [u8], format: InstallerFormat) -> Self {
        Self {
            data,
            position: 0,
            format,
        }
    }

    /// The current offset from the start of the buffer.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// How many bytes are left to read.
    pub(crate) fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    /// Reads the next `len` bytes.
    pub(crate) fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        if len > self.remaining() {
            return Err(Error::malformed(
                self.format,
                format!(
                    "unexpected end of data: needed {len} bytes at offset {}, {} available",
                    self.position,
                    self.remaining()
                ),
            ));
        }
        let bytes = &self.data[self.position..self.position + len];
        self.position += len;
        Ok(bytes)
    }

    /// Skips the next `len` bytes.
    pub(crate) fn skip(&mut self, len: usize) -> Result<()> {
        self.bytes(len).map(|_| ())
    }

    /// Reads a fixed-size array.
    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut array = [0_u8; N];
        array.copy_from_slice(self.bytes(N)?);
        Ok(array)
    }

    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(crate) fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    /// Reads a NUL-terminated byte string, returning it without the terminator.
    pub(crate) fn c_string(&mut self) -> Result<&'a [u8]> {
        let rest = &self.data[self.position..];
        let len = rest.iter().position(|&byte| byte == 0).ok_or_else(|| {
            Error::malformed(
                self.format,
                format!("unterminated string at offset {}", self.position),
            )
        })?;
        let string = self.bytes(len)?;
        self.skip(1)?;
        Ok(string)
    }
}

/// Reads exactly `len` bytes starting at `offset`.
///
/// Hitting the end of the stream is reported as a truncated `format` file.
pub(crate) fn read_at(
    reader: &mut (impl Read + Seek),
    offset: u64,
    len: usize,
    format: InstallerFormat,
) -> Result<Vec<u8>> {
    reader.seek(SeekFrom::Start(offset))?;
    let mut buffer = vec![0; len];
    reader
        .read_exact(&mut buffer)
        .map_err(|error| match error.kind() {
            io::ErrorKind::UnexpectedEof => Error::malformed(format, "file is truncated"),
            _ => Error::from(error),
        })?;
    Ok(buffer)
}

/// Decodes UTF-16LE bytes, replacing invalid sequences with U+FFFD.
pub(crate) fn utf16le_to_string(bytes: &[u8]) -> String {
    let (pairs, _odd_byte) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_le_bytes(pair)).collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_little_endian_values_in_sequence() -> Result<()> {
        let data = [0x01, 0x34, 0x12, 0x78, 0x56, 0x34, 0x12, 0xAA];
        let mut reader = ByteReader::new(&data, InstallerFormat::Cabinet);
        assert_eq!(reader.u8()?, 0x01);
        assert_eq!(reader.u16()?, 0x1234);
        assert_eq!(reader.u32()?, 0x1234_5678);
        assert_eq!(reader.position(), 7);
        assert_eq!(reader.remaining(), 1);
        Ok(())
    }

    #[test]
    fn running_out_of_data_is_a_malformed_error() {
        let mut reader = ByteReader::new(&[1, 2, 3], InstallerFormat::InnoSetup);
        let error = reader.u32().unwrap_err();
        assert!(matches!(
            error,
            Error::Malformed {
                format: InstallerFormat::InnoSetup,
                ..
            }
        ));
        // A failed read does not move the cursor.
        assert_eq!(reader.position(), 0);
    }

    #[test]
    fn decodes_utf16le() {
        let bytes: Vec<u8> = "Holley.exe"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(utf16le_to_string(&bytes), "Holley.exe");
    }
}
