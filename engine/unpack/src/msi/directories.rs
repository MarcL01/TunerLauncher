//! Resolving the MSI `Directory` table into install paths.
//!
//! Each directory row names its parent and a `DefaultDir` of the form
//! `target[:source]`, where each part is `short|long` or just `long`, and `.`
//! means "same directory as the parent". Following parents up from a directory
//! gives its install path.
//!
//! Paths are kept relative to a *root*: a directory whose real location is
//! only known at install time. Roots are named by their directory key, so
//! paths look like `ProgramFilesFolder/Haltech/NSP` or `APPDIR/Drivers`.
//! A directory is a root when it
//! - has no parent (normally `TARGETDIR`),
//! - is a standard Windows folder such as `ProgramFilesFolder`, or
//! - is assigned by a custom action (for example `APPDIR`).

use std::collections::{HashMap, HashSet};

use crate::{Error, InstallerFormat, Result};

/// Directory keys that Windows Installer resolves to system folders.
const STANDARD_FOLDERS: &[&str] = &[
    "AdminToolsFolder",
    "AppDataFolder",
    "CommonAppDataFolder",
    "CommonFiles64Folder",
    "CommonFilesFolder",
    "DesktopFolder",
    "FavoritesFolder",
    "FontsFolder",
    "LocalAppDataFolder",
    "MyPicturesFolder",
    "NetHoodFolder",
    "PersonalFolder",
    "PrintHoodFolder",
    "ProgramFiles64Folder",
    "ProgramFilesFolder",
    "ProgramMenuFolder",
    "RecentFolder",
    "SendToFolder",
    "StartMenuFolder",
    "StartupFolder",
    "System16Folder",
    "System64Folder",
    "SystemFolder",
    "TempFolder",
    "TemplateFolder",
    "WindowsFolder",
    "WindowsVolume",
];

/// One row of the `Directory` table.
#[derive(Debug, Clone)]
pub(super) struct DirectoryRow {
    pub key: String,
    pub parent: Option<String>,
    pub default_dir: String,
}

/// Install paths for every directory key, relative to its root.
#[derive(Debug, Default)]
pub(super) struct DirectoryTree {
    paths: HashMap<String, String>,
}

impl DirectoryTree {
    /// Resolves every row. `assigned_roots` lists directory keys set by custom actions.
    pub(super) fn resolve(rows: &[DirectoryRow], assigned_roots: &HashSet<String>) -> Result<Self> {
        let rows_by_key: HashMap<&str, &DirectoryRow> =
            rows.iter().map(|row| (row.key.as_str(), row)).collect();
        let mut tree = Self::default();
        for row in rows {
            tree.resolve_key(&row.key, &rows_by_key, assigned_roots, 0)?;
        }
        Ok(tree)
    }

    /// The path of the directory `key`, if it exists.
    pub(super) fn path(&self, key: &str) -> Option<&str> {
        self.paths.get(key).map(String::as_str)
    }

    fn resolve_key(
        &mut self,
        key: &str,
        rows: &HashMap<&str, &DirectoryRow>,
        assigned_roots: &HashSet<String>,
        depth: usize,
    ) -> Result<String> {
        if let Some(path) = self.paths.get(key) {
            return Ok(path.clone());
        }
        if depth > rows.len() {
            let detail = format!("directory {key:?} is part of a parent cycle");
            return Err(Error::malformed(InstallerFormat::Msi, detail));
        }
        let row = rows.get(key).ok_or_else(|| {
            Error::malformed(
                InstallerFormat::Msi,
                format!("unknown parent directory {key:?}"),
            )
        })?;

        let parent = row.parent.as_deref().filter(|&parent| parent != key);
        let is_root =
            parent.is_none() || STANDARD_FOLDERS.contains(&key) || assigned_roots.contains(key);

        let path = match parent {
            Some(parent) if !is_root => {
                let parent_path = self.resolve_key(parent, rows, assigned_roots, depth + 1)?;
                match target_name(&row.default_dir) {
                    "." | "" => parent_path,
                    name => format!("{parent_path}/{name}"),
                }
            }
            _ => key.to_owned(),
        };
        self.paths.insert(key.to_owned(), path.clone());
        Ok(path)
    }
}

/// The long name from a `short|long` pair (or the name itself if there is no pair).
pub(super) fn long_name(name: &str) -> &str {
    name.split_once('|').map_or(name, |(_, long)| long)
}

/// The long install-time name from a `DefaultDir` value of the form `target[:source]`.
fn target_name(default_dir: &str) -> &str {
    let target = default_dir
        .split_once(':')
        .map_or(default_dir, |(target, _)| target);
    long_name(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, parent: Option<&str>, default_dir: &str) -> DirectoryRow {
        DirectoryRow {
            key: key.into(),
            parent: parent.map(Into::into),
            default_dir: default_dir.into(),
        }
    }

    #[test]
    fn resolves_nested_directories_below_their_root() -> Result<()> {
        let rows = [
            row("TARGETDIR", None, "SourceDir"),
            row("ProgramFilesFolder", Some("TARGETDIR"), "."),
            row("HALTECH", Some("ProgramFilesFolder"), "HALTECH|Haltech"),
            row("APPDIR", Some("HALTECH"), "NSP:Source"),
            row("DRIVERS", Some("APPDIR"), "DRIVERS|USB Drivers"),
            row("SAME", Some("DRIVERS"), "."),
        ];
        let assigned = HashSet::from(["APPDIR".to_owned()]);
        let tree = DirectoryTree::resolve(&rows, &assigned)?;

        assert_eq!(tree.path("TARGETDIR"), Some("TARGETDIR"));
        assert_eq!(tree.path("HALTECH"), Some("ProgramFilesFolder/Haltech"));
        assert_eq!(tree.path("APPDIR"), Some("APPDIR"));
        assert_eq!(tree.path("DRIVERS"), Some("APPDIR/USB Drivers"));
        assert_eq!(tree.path("SAME"), Some("APPDIR/USB Drivers"));
        Ok(())
    }

    #[test]
    fn without_custom_actions_the_full_path_is_used() -> Result<()> {
        let rows = [
            row("TARGETDIR", None, "SourceDir"),
            row("ProgramFilesFolder", Some("TARGETDIR"), "."),
            row("APPDIR", Some("ProgramFilesFolder"), "NSP"),
        ];
        let tree = DirectoryTree::resolve(&rows, &HashSet::new())?;
        assert_eq!(tree.path("APPDIR"), Some("ProgramFilesFolder/NSP"));
        Ok(())
    }

    #[test]
    fn rejects_cycles_and_dangling_parents() {
        let cycle = [row("A", Some("B"), "a"), row("B", Some("A"), "b")];
        assert!(DirectoryTree::resolve(&cycle, &HashSet::new()).is_err());

        let dangling = [row("A", Some("MISSING"), "a")];
        assert!(DirectoryTree::resolve(&dangling, &HashSet::new()).is_err());
    }
}
