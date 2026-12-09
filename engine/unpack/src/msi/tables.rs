//! Reading MSI database tables into typed rows.
//!
//! Optional tables that are absent yield no rows. Optional columns that are
//! absent read as `None`, so packages built by different authoring tools all
//! work. Missing required values are reported as malformed.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek};

use ::msi::{Package, Row, Select};

use super::directories::DirectoryRow;
use super::{CustomAction, RegistryRoot, RegistryValue};
use crate::{Error, InstallerFormat, Result};

/// A `File` table row before its install path is resolved.
pub(super) struct FileRow {
    pub key: String,
    pub component: String,
    pub name: String,
    pub size: u64,
    pub version: Option<String>,
}

/// A `Media` table row.
pub(super) struct MediaRow {
    pub cabinet: Option<String>,
}

/// A `Shortcut` table row before its directory is resolved.
pub(super) struct ShortcutRow {
    pub name: String,
    pub directory: String,
    pub target: String,
    pub arguments: Option<String>,
}

pub(super) fn properties<F: Read + Seek>(
    package: &mut Package<F>,
) -> Result<BTreeMap<String, String>> {
    rows(package, "Property")?
        .iter()
        .map(|row| {
            Ok((
                required(row, "Property", "Property")?,
                text(row, "Value").unwrap_or_default(),
            ))
        })
        .collect()
}

pub(super) fn directories<F: Read + Seek>(package: &mut Package<F>) -> Result<Vec<DirectoryRow>> {
    rows(package, "Directory")?
        .iter()
        .map(|row| {
            Ok(DirectoryRow {
                key: required(row, "Directory", "Directory")?,
                parent: text(row, "Directory_Parent"),
                default_dir: required(row, "Directory", "DefaultDir")?,
            })
        })
        .collect()
}

/// Maps each component key to its directory key.
pub(super) fn component_directories<F: Read + Seek>(
    package: &mut Package<F>,
) -> Result<BTreeMap<String, String>> {
    rows(package, "Component")?
        .iter()
        .map(|row| {
            Ok((
                required(row, "Component", "Component")?,
                required(row, "Component", "Directory_")?,
            ))
        })
        .collect()
}

pub(super) fn files<F: Read + Seek>(package: &mut Package<F>) -> Result<Vec<FileRow>> {
    rows(package, "File")?
        .iter()
        .map(|row| {
            Ok(FileRow {
                key: required(row, "File", "File")?,
                component: required(row, "File", "Component_")?,
                name: required(row, "File", "FileName")?,
                size: int(row, "FileSize").map_or(0, |size| u64::from(size as u32)),
                version: text(row, "Version"),
            })
        })
        .collect()
}

pub(super) fn media<F: Read + Seek>(package: &mut Package<F>) -> Result<Vec<MediaRow>> {
    Ok(rows(package, "Media")?
        .iter()
        .map(|row| MediaRow {
            cabinet: text(row, "Cabinet"),
        })
        .collect())
}

pub(super) fn registry<F: Read + Seek>(package: &mut Package<F>) -> Result<Vec<RegistryValue>> {
    rows(package, "Registry")?
        .iter()
        .map(|row| {
            let root = int(row, "Root").unwrap_or_default();
            let root = RegistryRoot::from_msi(root).ok_or_else(|| {
                Error::malformed(
                    InstallerFormat::Msi,
                    format!("unknown registry root {root}"),
                )
            })?;
            Ok(RegistryValue {
                root,
                key: required(row, "Registry", "Key")?,
                name: text(row, "Name"),
                value: text(row, "Value"),
                component: required(row, "Registry", "Component_")?,
            })
        })
        .collect()
}

pub(super) fn shortcuts<F: Read + Seek>(package: &mut Package<F>) -> Result<Vec<ShortcutRow>> {
    rows(package, "Shortcut")?
        .iter()
        .map(|row| {
            Ok(ShortcutRow {
                name: required(row, "Shortcut", "Name")?,
                directory: required(row, "Shortcut", "Directory_")?,
                target: required(row, "Shortcut", "Target")?,
                arguments: text(row, "Arguments"),
            })
        })
        .collect()
}

pub(super) fn custom_actions<F: Read + Seek>(
    package: &mut Package<F>,
) -> Result<Vec<CustomAction>> {
    rows(package, "CustomAction")?
        .iter()
        .map(|row| {
            Ok(CustomAction {
                action: required(row, "CustomAction", "Action")?,
                kind: int(row, "Type").unwrap_or_default(),
                source: text(row, "Source"),
                target: text(row, "Target"),
            })
        })
        .collect()
}

/// All rows of `table`, or none if the package doesn't have it.
fn rows<F: Read + Seek>(package: &mut Package<F>, table: &str) -> Result<Vec<Row>> {
    if !package.has_table(table) {
        return Ok(Vec::new());
    }
    let rows = package
        .select_rows(Select::table(table))
        .map_err(msi_error)?;
    Ok(rows.collect())
}

/// A string column's value, if the column exists and isn't null.
fn text(row: &Row, column: &str) -> Option<String> {
    row.has_column(column)
        .then(|| row[column].as_str().map(str::to_owned))
        .flatten()
}

/// An integer column's value, if the column exists and isn't null.
fn int(row: &Row, column: &str) -> Option<i32> {
    row.has_column(column)
        .then(|| row[column].as_int())
        .flatten()
}

/// A string column that must be present.
fn required(row: &Row, table: &str, column: &str) -> Result<String> {
    text(row, column).ok_or_else(|| {
        Error::malformed(
            InstallerFormat::Msi,
            format!("{table} row without a {column} value"),
        )
    })
}

/// Converts an error from the `msi` crate. It reports invalid databases as I/O
/// errors; those are reclassified as malformed input.
pub(super) fn msi_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput | io::ErrorKind::NotFound => {
            Error::malformed(InstallerFormat::Msi, error.to_string())
        }
        _ => Error::from(error),
    }
}
