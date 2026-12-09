//! The primitive encodings used by Inno Setup's serialized records.
//!
//! Records are Delphi structures written field by field, little-endian:
//! - strings are a `u32` byte length followed by the bytes (UTF-16LE text for
//!   the Unicode builds this crate supports, raw bytes for binary data);
//! - enums are a single byte;
//! - sets of flags are bit fields of `ceil(n / 8)` bytes, except that 3-byte
//!   sets are padded to 4 bytes;
//! - a Windows version range is 20 bytes.

use std::ops::{Deref, DerefMut};

use crate::binary::{ByteReader, utf16le_to_string};
use crate::{InstallerFormat, Result};

const WINDOWS_VERSION_RANGE_LEN: usize = 20;

/// A [`ByteReader`] with Inno Setup's string and flag encodings.
pub(super) struct Fields<'a>(ByteReader<'a>);

impl<'a> Fields<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Self(ByteReader::new(data, InstallerFormat::InnoSetup))
    }

    /// Reads a UTF-16LE text string.
    pub(super) fn string(&mut self) -> Result<String> {
        Ok(utf16le_to_string(self.raw_string()?))
    }

    /// Reads a string's bytes without decoding them.
    pub(super) fn raw_string(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.bytes(len)
    }

    /// Skips `count` strings.
    pub(super) fn skip_strings(&mut self, count: usize) -> Result<()> {
        for _ in 0..count {
            self.raw_string()?;
        }
        Ok(())
    }

    /// Skips the minimum and maximum Windows versions an entry applies to.
    pub(super) fn skip_windows_version_range(&mut self) -> Result<()> {
        self.skip(WINDOWS_VERSION_RANGE_LEN)
    }

    /// Reads a set stored with the members of `order`, returning the members present.
    pub(super) fn flags<F: Copy>(&mut self, order: &[F]) -> Result<Vec<F>> {
        let bits = self.bytes(flag_set_len(order.len()))?;
        Ok(order
            .iter()
            .enumerate()
            .filter(|(index, _)| bits[index / 8] & (1 << (index % 8)) != 0)
            .map(|(_, &flag)| flag)
            .collect())
    }

    /// Skips a set with `count` possible members.
    pub(super) fn skip_flags(&mut self, count: usize) -> Result<()> {
        self.skip(flag_set_len(count))
    }
}

impl<'a> Deref for Fields<'a> {
    type Target = ByteReader<'a>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Fields<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

/// The stored size in bytes of a Delphi set with `count` members.
fn flag_set_len(count: usize) -> usize {
    match count.div_ceil(8) {
        3 => 4,
        len => len,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_byte_sets_are_padded_to_four() {
        assert_eq!(flag_set_len(1), 1);
        assert_eq!(flag_set_len(8), 1);
        assert_eq!(flag_set_len(9), 2);
        assert_eq!(flag_set_len(17), 4);
        assert_eq!(flag_set_len(24), 4);
        assert_eq!(flag_set_len(32), 4);
        assert_eq!(flag_set_len(33), 5);
    }

    #[test]
    fn reads_flags_in_declaration_order() -> Result<()> {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Flag {
            A,
            B,
            C,
        }
        let data = [0b0000_0101, 0xAA];
        let mut fields = Fields::new(&data);
        assert_eq!(
            fields.flags(&[Flag::A, Flag::B, Flag::C])?,
            [Flag::A, Flag::C]
        );
        assert_eq!(fields.remaining(), 1);
        Ok(())
    }

    #[test]
    fn reads_length_prefixed_utf16_strings() -> Result<()> {
        let mut data = 8_u32.to_le_bytes().to_vec();
        data.extend("{app}".encode_utf16().take(4).flat_map(u16::to_le_bytes));
        let mut fields = Fields::new(&data);
        assert_eq!(fields.string()?, "{app");
        Ok(())
    }
}
