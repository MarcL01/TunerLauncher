//! Builders for the synthetic fixtures used by unit tests.

use std::io::{Cursor, Write};

/// A cabinet folder to build: its compression and `(name, contents)` files.
pub(crate) type FolderSpec<'a> = (cab::CompressionType, &'a [(&'a str, &'a [u8])]);

/// Builds a cabinet with one folder per spec.
pub(crate) fn build_cabinet(folders: &[FolderSpec<'_>]) -> Vec<u8> {
    let mut builder = cab::CabinetBuilder::new();
    for (compression, files) in folders {
        let folder = builder.add_folder(*compression);
        for (name, _) in *files {
            folder.add_file(*name);
        }
    }

    let mut writer = builder
        .build(Cursor::new(Vec::new()))
        .expect("start cabinet");
    let mut contents = folders
        .iter()
        .flat_map(|(_, files)| files.iter().map(|(_, data)| *data));
    while let Some(mut file) = writer.next_file().expect("next cabinet file") {
        file.write_all(contents.next().expect("contents for every file"))
            .expect("write file");
    }
    writer.finish().expect("finish cabinet").into_inner()
}

/// Deterministic, compressible data, large enough to span several 32 KiB blocks.
pub(crate) fn sample_data(len: usize) -> Vec<u8> {
    let words = [b"Nexus ".as_slice(), b"R5 ", b"ECU ", b"iC-7 ", b"dash\n"];
    let mut seed = 12345_u32;
    let mut data = Vec::with_capacity(len);
    while data.len() < len {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        data.extend_from_slice(words[(seed >> 16) as usize % words.len()]);
    }
    data.truncate(len);
    data
}
