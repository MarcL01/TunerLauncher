//! Data entries: where each stored file's contents are, and how to check them.
//!
//! File contents are stored in *chunks*. A chunk is one compressed stream,
//! often holding many files back to back (solid compression). Each data entry
//! names its chunk by offset and its own position inside the decompressed chunk.

use super::InnoVersion;
use super::fields::Fields;
use crate::Result;

/// The expected hash of a file's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Checksum {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

/// Data entry flags, in storage order for Inno Setup 6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DataFlag {
    VersionInfoValid,
    VersionInfoNotValid,
    TimeStampInUtc,
    IsUninstallerExe,
    CallInstructionOptimized,
    Touch,
    ChunkEncrypted,
    ChunkCompressed,
    SolidBreak,
    Sign,
    SignOnce,
}

fn data_flags(version: InnoVersion) -> Vec<DataFlag> {
    use DataFlag::*;
    let mut flags = vec![
        VersionInfoValid,
        VersionInfoNotValid,
        TimeStampInUtc,
        IsUninstallerExe,
        CallInstructionOptimized,
        Touch,
        ChunkEncrypted,
        ChunkCompressed,
        SolidBreak,
    ];
    if version < InnoVersion::V6_3_0 {
        flags.extend([Sign, SignOnce]);
    }
    flags
}

/// Where a stored file's contents are and how they are encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DataEntry {
    /// Offset of the chunk from the start of the installer's data.
    pub chunk_offset: u64,
    /// Compressed size of the chunk.
    pub chunk_size: u64,
    /// Offset of the file inside the decompressed chunk.
    pub file_offset: u64,
    /// Size of the file.
    pub file_size: u64,
    pub checksum: Checksum,
    pub flags: Vec<DataFlag>,
}

impl DataEntry {
    pub(super) fn has(&self, flag: DataFlag) -> bool {
        self.flags.contains(&flag)
    }
}

/// Reads one data entry from the data block.
pub(super) fn read_data_entry(fields: &mut Fields<'_>, version: InnoVersion) -> Result<DataEntry> {
    fields.skip(4 + 4)?; // first and last disk slice
    let chunk_offset = u64::from(fields.u32()?);
    let file_offset = fields.u64()?;
    let file_size = fields.u64()?;
    let chunk_size = fields.u64()?;
    let checksum = if version >= InnoVersion::V6_4_0 {
        Checksum::Sha256(fields.array()?)
    } else {
        Checksum::Sha1(fields.array()?)
    };
    fields.skip(8 + 4 + 4)?; // timestamp, file version (most and least significant)
    let flags = fields.flags(&data_flags(version))?;
    if version >= InnoVersion::V6_3_0 {
        fields.skip(1)?; // signing mode
    }
    Ok(DataEntry {
        chunk_offset,
        chunk_size,
        file_offset,
        file_size,
        checksum,
        flags,
    })
}
