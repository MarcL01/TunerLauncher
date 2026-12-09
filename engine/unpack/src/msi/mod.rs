//! Windows Installer packages (`.msi`).
//!
//! An MSI is a database stored in an OLE compound file. The tables describe
//! what gets installed where; the files themselves are stored in cabinets,
//! either embedded as streams in the package (`Media.Cabinet` = `#name`) or
//! shipped next to it.
//!
//! [`MsiPackage`] exposes the tables TunerLauncher needs (files with resolved
//! install paths, properties, registry values, shortcuts and custom actions)
//! and extracts files into their install layout. See [`directories`] for how
//! install paths are written.

mod directories;
mod tables;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use crate::cab::{CabFile, Cabinet};
use crate::output::OutputDir;
use crate::{Entry, Error, ExtractSummary, Installer, InstallerFormat, Result};
use directories::{DirectoryTree, long_name};
use tables::msi_error;

const FORMAT: InstallerFormat = InstallerFormat::Msi;

/// Custom action types (low six bits) that assign a directory or property.
const CUSTOM_ACTION_SET_DIRECTORY: i32 = 35;
const CUSTOM_ACTION_SET_PROPERTY: i32 = 51;

/// A Windows Installer package.
pub struct MsiPackage {
    package: ::msi::Package<File>,
    /// Directory containing the package, where external cabinets live.
    source_directory: PathBuf,
    properties: BTreeMap<String, String>,
    files: Vec<MsiFile>,
    cabinets: Vec<String>,
    registry: Vec<RegistryValue>,
    shortcuts: Vec<Shortcut>,
    custom_actions: Vec<CustomAction>,
}

/// A file installed by the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsiFile {
    /// The `File` table key, which is also the file's name inside its cabinet.
    pub key: String,
    /// Where the file is installed, e.g. `APPDIR/NSP.exe`.
    pub install_path: String,
    /// Size in bytes.
    pub size: u64,
    /// File version, for versioned files.
    pub version: Option<String>,
    /// The component that installs the file.
    pub component: String,
}

/// The registry hive a value is written to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryRoot {
    /// `HKCU` for per-user installs, `HKLM` for per-machine installs.
    UserOrMachine,
    /// `HKEY_CLASSES_ROOT`.
    ClassesRoot,
    /// `HKEY_CURRENT_USER`.
    CurrentUser,
    /// `HKEY_LOCAL_MACHINE`.
    LocalMachine,
    /// `HKEY_USERS`.
    Users,
}

impl RegistryRoot {
    fn from_msi(root: i32) -> Option<Self> {
        match root {
            -1 => Some(Self::UserOrMachine),
            0 => Some(Self::ClassesRoot),
            1 => Some(Self::CurrentUser),
            2 => Some(Self::LocalMachine),
            3 => Some(Self::Users),
            _ => None,
        }
    }
}

/// A registry value written by the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryValue {
    /// The hive.
    pub root: RegistryRoot,
    /// The key path below the hive.
    pub key: String,
    /// The value name; `None` for the default value.
    pub name: Option<String>,
    /// The value in MSI formatted-string syntax (e.g. `#1` for a DWORD).
    pub value: Option<String>,
    /// The component that writes the value.
    pub component: String,
}

/// A shortcut created by the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// The shortcut's display name.
    pub name: String,
    /// Where the shortcut is created, e.g. `ProgramMenuFolder/Haltech`.
    pub directory: String,
    /// The target: a feature key (advertised shortcut) or a formatted path such as `[#NSP.exe]`.
    pub target: String,
    /// Command-line arguments.
    pub arguments: Option<String>,
}

/// A custom action defined by the package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomAction {
    /// The action's name.
    pub action: String,
    /// The `Type` bit field (source, target and scheduling options).
    pub kind: i32,
    /// The action's source (a property, directory, binary or file key).
    pub source: Option<String>,
    /// The action's target (a formatted string, entry point or command line).
    pub target: Option<String>,
}

impl MsiPackage {
    /// Opens the package at `path` and reads its tables.
    pub fn open(path: &Path) -> Result<Self> {
        let mut package = ::msi::Package::open(File::open(path)?).map_err(msi_error)?;

        let properties = tables::properties(&mut package)?;
        let custom_actions = tables::custom_actions(&mut package)?;
        let directories = DirectoryTree::resolve(
            &tables::directories(&mut package)?,
            &directories_assigned_by(&custom_actions),
        )?;
        let component_directories = tables::component_directories(&mut package)?;

        let mut files = Vec::new();
        for row in tables::files(&mut package)? {
            let directory = component_directories
                .get(&row.component)
                .and_then(|directory| directories.path(directory))
                .ok_or_else(|| {
                    let detail = format!("file {:?} has no resolvable directory", row.key);
                    Error::malformed(FORMAT, detail)
                })?;
            files.push(MsiFile {
                install_path: format!("{directory}/{}", long_name(&row.name)),
                key: row.key,
                size: row.size,
                version: row.version,
                component: row.component,
            });
        }

        let shortcuts = tables::shortcuts(&mut package)?
            .into_iter()
            .map(|row| Shortcut {
                name: long_name(&row.name).to_owned(),
                directory: directories
                    .path(&row.directory)
                    .unwrap_or(&row.directory)
                    .to_owned(),
                target: row.target,
                arguments: row.arguments,
            })
            .collect();

        Ok(Self {
            cabinets: tables::media(&mut package)?
                .into_iter()
                .filter_map(|row| row.cabinet)
                .collect(),
            registry: tables::registry(&mut package)?,
            package,
            source_directory: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            properties,
            files,
            shortcuts,
            custom_actions,
        })
    }

    /// The value of the property `name` from the `Property` table.
    pub fn property(&self, name: &str) -> Option<&str> {
        self.properties.get(name).map(String::as_str)
    }

    /// All properties from the `Property` table.
    pub fn properties(&self) -> &BTreeMap<String, String> {
        &self.properties
    }

    /// The files the package installs.
    pub fn files(&self) -> &[MsiFile] {
        &self.files
    }

    /// The registry values the package writes.
    pub fn registry_values(&self) -> &[RegistryValue] {
        &self.registry
    }

    /// The shortcuts the package creates.
    pub fn shortcuts(&self) -> &[Shortcut] {
        &self.shortcuts
    }

    /// The package's custom actions.
    pub fn custom_actions(&self) -> &[CustomAction] {
        &self.custom_actions
    }

    /// Extracts every file in the package's cabinets to its install path below `output`.
    fn extract_cabinets(&mut self, output: &mut OutputDir) -> Result<()> {
        let files_by_key: HashMap<&str, &MsiFile> = self
            .files
            .iter()
            .map(|file| (file.key.as_str(), file))
            .collect();
        let mut extracted = HashSet::new();

        for cabinet_name in &self.cabinets {
            let mut visit = |cab_file: &CabFile, contents: &mut dyn Read| match files_by_key
                .get(cab_file.name.as_str())
            {
                Some(file) => {
                    extracted.insert(file.key.as_str());
                    output.write(&file.install_path, contents)
                }
                None => {
                    output.skip(&cab_file.name, "not listed in the File table");
                    Ok(())
                }
            };
            match cabinet_name.strip_prefix('#') {
                Some(stream) => {
                    let reader = self.package.read_stream(stream).map_err(msi_error)?;
                    Cabinet::new(BufReader::new(reader))?.for_each_file(&mut visit)?;
                }
                None => {
                    let path = self.source_directory.join(cabinet_name);
                    Cabinet::open(&path)?.for_each_file(&mut visit)?;
                }
            }
        }

        for file in &self.files {
            if !extracted.contains(file.key.as_str()) {
                output.skip(
                    &file.install_path,
                    "not stored in any of the package's cabinets",
                );
            }
        }
        Ok(())
    }
}

impl Installer for MsiPackage {
    fn format(&self) -> InstallerFormat {
        FORMAT
    }

    fn entries(&self) -> Vec<Entry> {
        self.files
            .iter()
            .map(|file| Entry {
                path: file.install_path.clone(),
                size: file.size,
            })
            .collect()
    }

    fn extract_all(&mut self, destination: &Path) -> Result<ExtractSummary> {
        let mut output = OutputDir::create(destination)?;
        self.extract_cabinets(&mut output)?;
        Ok(output.finish())
    }
}

/// Directory keys whose location is assigned at install time by a custom action.
fn directories_assigned_by(custom_actions: &[CustomAction]) -> HashSet<String> {
    custom_actions
        .iter()
        .filter(|action| {
            matches!(
                action.kind & 0x3F,
                CUSTOM_ACTION_SET_DIRECTORY | CUSTOM_ACTION_SET_PROPERTY
            )
        })
        .filter_map(|action| action.source.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{build_cabinet, sample_data};
    use ::msi::{Column, Insert, PackageType, Value};
    use std::io::{Cursor, Write};

    fn text(value: &str) -> Value {
        Value::Str(value.to_owned())
    }

    /// Builds a small package resembling the Haltech NSP installer: an
    /// embedded MSZIP cabinet and an install directory set by a custom action.
    fn build_package(cabinet: &[u8]) -> ::msi::Package<Cursor<Vec<u8>>> {
        let mut package = ::msi::Package::create(PackageType::Installer, Cursor::new(Vec::new()))
            .expect("create package");
        let mut table = |name: &str, columns: Vec<Column>, rows: Vec<Vec<Value>>| {
            package.create_table(name, columns).expect("create table");
            package
                .insert_rows(Insert::into(name).rows(rows))
                .expect("insert rows");
        };

        table(
            "Property",
            vec![
                Column::build("Property").primary_key().id_string(72),
                Column::build("Value").text_string(0),
            ],
            vec![
                vec![text("ProductName"), text("NSP")],
                vec![text("ProductVersion"), text("1.49.2")],
            ],
        );
        table(
            "Directory",
            vec![
                Column::build("Directory").primary_key().id_string(72),
                Column::build("Directory_Parent").nullable().id_string(72),
                Column::build("DefaultDir").string(255),
            ],
            vec![
                vec![text("TARGETDIR"), Value::Null, text("SourceDir")],
                vec![text("ProgramFilesFolder"), text("TARGETDIR"), text(".")],
                vec![text("APPDIR"), text("ProgramFilesFolder"), text("NSP")],
                vec![text("DRIVERS"), text("APPDIR"), text("DRIVERS|USB Drivers")],
            ],
        );
        table(
            "Component",
            vec![
                Column::build("Component").primary_key().id_string(72),
                Column::build("Directory_").id_string(72),
            ],
            vec![
                vec![text("Main"), text("APPDIR")],
                vec![text("Drivers"), text("DRIVERS")],
            ],
        );
        table(
            "File",
            vec![
                Column::build("File").primary_key().id_string(72),
                Column::build("Component_").id_string(72),
                Column::build("FileName").string(255),
                Column::build("FileSize").int32(),
                Column::build("Version").nullable().string(72),
                Column::build("Sequence").int16(),
            ],
            vec![
                vec![
                    text("NSP.exe"),
                    text("Main"),
                    text("NSP.exe"),
                    Value::Int(100_000),
                    text("1.49.2.0"),
                    Value::Int(1),
                ],
                vec![
                    text("ftdi.inf"),
                    text("Drivers"),
                    text("ftdibus.inf"),
                    Value::Int(5),
                    Value::Null,
                    Value::Int(2),
                ],
                vec![
                    text("missing"),
                    text("Main"),
                    text("missing.txt"),
                    Value::Int(1),
                    Value::Null,
                    Value::Int(3),
                ],
            ],
        );
        table(
            "Media",
            vec![
                Column::build("DiskId").primary_key().int16(),
                Column::build("LastSequence").int16(),
                Column::build("Cabinet").nullable().string(255),
            ],
            vec![vec![Value::Int(1), Value::Int(3), text("#disk1.cab")]],
        );
        table(
            "CustomAction",
            vec![
                Column::build("Action").primary_key().id_string(72),
                Column::build("Type").int16(),
                Column::build("Source").nullable().id_string(72),
                Column::build("Target").nullable().string(255),
            ],
            vec![vec![
                text("SET_APPDIR"),
                Value::Int(307),
                text("APPDIR"),
                text(r"[ProgramFilesFolder]Haltech\NSP"),
            ]],
        );

        package
            .write_stream("disk1.cab")
            .expect("create stream")
            .write_all(cabinet)
            .expect("write stream");
        package.flush().expect("flush package");
        package
    }

    #[test]
    fn resolves_install_paths_and_extracts_embedded_cabinets() -> Result<()> {
        let program = sample_data(100_000);
        let cabinet = build_cabinet(&[(
            cab::CompressionType::MsZip,
            &[("NSP.exe", &program), ("ftdi.inf", b"[Version]")],
        )]);
        let bytes = build_package(&cabinet)
            .into_inner()
            .expect("package bytes")
            .into_inner();

        let directory = tempfile::tempdir()?;
        let path = directory.path().join("NSPSetup.msi");
        std::fs::write(&path, bytes)?;
        let mut package = MsiPackage::open(&path)?;

        assert_eq!(package.property("ProductVersion"), Some("1.49.2"));
        assert_eq!(
            package.custom_actions()[0].kind & 0x3F,
            CUSTOM_ACTION_SET_PROPERTY
        );
        assert_eq!(
            package.entries(),
            [
                Entry {
                    path: "APPDIR/NSP.exe".into(),
                    size: 100_000
                },
                Entry {
                    path: "APPDIR/USB Drivers/ftdibus.inf".into(),
                    size: 5
                },
                Entry {
                    path: "APPDIR/missing.txt".into(),
                    size: 1
                },
            ]
        );

        let output = directory.path().join("out");
        let summary = package.extract_all(&output)?;
        assert_eq!(summary.files_written, 2);
        assert_eq!(summary.skipped.len(), 1);
        assert_eq!(summary.skipped[0].path, "APPDIR/missing.txt");
        assert_eq!(std::fs::read(output.join("APPDIR/NSP.exe"))?, program);
        assert_eq!(
            std::fs::read(output.join("APPDIR/USB Drivers/ftdibus.inf"))?,
            b"[Version]"
        );
        Ok(())
    }

    #[test]
    fn rejects_files_that_are_not_packages() -> Result<()> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), b"not an msi")?;
        assert!(MsiPackage::open(file.path()).is_err());
        Ok(())
    }
}
