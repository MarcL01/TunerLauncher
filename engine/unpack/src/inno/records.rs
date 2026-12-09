//! The records that follow the setup header in the setup block.
//!
//! Files, registry values, shortcuts and run entries are parsed into public
//! types. The other record types are skipped, since only their size matters.
//! Every record ends with the members of a flag set, listed here in storage
//! order.

use super::InnoVersion;
use super::fields::Fields;
use crate::binary::utf16le_to_string;
use crate::{Error, InstallerFormat, Result};

/// Conditions that decide whether a record applies to an installation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conditions {
    /// `Components:` expression.
    pub components: String,
    /// `Tasks:` expression.
    pub tasks: String,
    /// `Languages:` list.
    pub languages: String,
    /// `Check:` function call.
    pub check: String,
    /// `AfterInstall:` function call.
    pub after_install: String,
    /// `BeforeInstall:` function call.
    pub before_install: String,
}

impl Conditions {
    fn read(fields: &mut Fields<'_>) -> Result<Self> {
        Ok(Self {
            components: fields.string()?,
            tasks: fields.string()?,
            languages: fields.string()?,
            check: fields.string()?,
            after_install: fields.string()?,
            before_install: fields.string()?,
        })
    }
}

/// A `[Files]` record: one file to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnoFile {
    /// Source path for external files; empty for files stored in the installer.
    pub source: String,
    /// Install path with Inno Setup constants, e.g. `{app}\Holley.exe`.
    pub destination: String,
    /// Index of the stored data, or `None` for external files.
    pub location: Option<usize>,
    /// Windows file attributes to apply.
    pub attributes: u32,
    /// Flags from the script.
    pub flags: Vec<FileFlag>,
    /// When the file is installed.
    pub conditions: Conditions,
}

/// `[Files]` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum FileFlag {
    ConfirmOverwrite,
    NeverUninstall,
    RestartReplace,
    DeleteAfterInstall,
    RegisterServer,
    RegisterTypeLib,
    SharedFile,
    CompareTimeStamp,
    FontIsNotTrueType,
    SkipIfSourceDoesntExist,
    OverwriteReadOnly,
    OverwriteSameVersion,
    CustomDestName,
    OnlyIfDestFileExists,
    NoRegError,
    UninsRestartDelete,
    OnlyIfDoesntExist,
    IgnoreVersion,
    PromptIfOlder,
    DontCopy,
    UninsRemoveReadOnly,
    RecurseSubDirsExternal,
    ReplaceSameVersionIfContentsDiffer,
    DontVerifyChecksum,
    UninsNoSharedFilePrompt,
    CreateAllSubDirs,
    Bits32,
    Bits64,
    ExternalSizePreset,
    SetNtfsCompression,
    UnsetNtfsCompression,
    GacInstall,
}

const FILE_FLAGS: &[FileFlag] = {
    use FileFlag::*;
    &[
        ConfirmOverwrite,
        NeverUninstall,
        RestartReplace,
        DeleteAfterInstall,
        RegisterServer,
        RegisterTypeLib,
        SharedFile,
        CompareTimeStamp,
        FontIsNotTrueType,
        SkipIfSourceDoesntExist,
        OverwriteReadOnly,
        OverwriteSameVersion,
        CustomDestName,
        OnlyIfDestFileExists,
        NoRegError,
        UninsRestartDelete,
        OnlyIfDoesntExist,
        IgnoreVersion,
        PromptIfOlder,
        DontCopy,
        UninsRemoveReadOnly,
        RecurseSubDirsExternal,
        ReplaceSameVersionIfContentsDiffer,
        DontVerifyChecksum,
        UninsNoSharedFilePrompt,
        CreateAllSubDirs,
        Bits32,
        Bits64,
        ExternalSizePreset,
        SetNtfsCompression,
        UnsetNtfsCompression,
        GacInstall,
    ]
};

/// Marks a file whose data is not stored in the installer.
const EXTERNAL_LOCATION: u32 = u32::MAX;

pub(super) fn read_file(fields: &mut Fields<'_>) -> Result<InnoFile> {
    let source = fields.string()?;
    let destination = fields.string()?;
    fields.skip_strings(2)?; // font name, strong assembly name
    let conditions = Conditions::read(fields)?;
    fields.skip_windows_version_range()?;
    let location = fields.u32()?;
    let attributes = fields.u32()?;
    fields.skip(8 + 2)?; // external size, permission index
    let flags = fields.flags(FILE_FLAGS)?;
    fields.skip(1)?; // file type (user file or uninstaller)

    Ok(InnoFile {
        source,
        destination,
        location: (location != EXTERNAL_LOCATION).then_some(location as usize),
        attributes,
        flags,
        conditions,
    })
}

/// A registry hive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryHive {
    /// `HKEY_CLASSES_ROOT`.
    ClassesRoot,
    /// `HKEY_CURRENT_USER`.
    CurrentUser,
    /// `HKEY_LOCAL_MACHINE`.
    LocalMachine,
    /// `HKEY_USERS`.
    Users,
    /// `HKEY_PERFORMANCE_DATA`.
    PerformanceData,
    /// `HKEY_CURRENT_CONFIG`.
    CurrentConfig,
    /// `HKEY_DYN_DATA`.
    DynData,
    /// A value this crate doesn't recognize.
    Other(u32),
}

impl RegistryHive {
    fn from_stored(value: u32) -> Self {
        match value & !0x8000_0000 {
            0 => Self::ClassesRoot,
            1 => Self::CurrentUser,
            2 => Self::LocalMachine,
            3 => Self::Users,
            4 => Self::PerformanceData,
            5 => Self::CurrentConfig,
            6 => Self::DynData,
            _ => Self::Other(value),
        }
    }
}

/// The type of a registry value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryValueType {
    /// No value is written (the record only creates or deletes keys).
    None,
    /// `REG_SZ`.
    String,
    /// `REG_EXPAND_SZ`.
    ExpandString,
    /// `REG_DWORD`.
    DWord,
    /// `REG_BINARY`.
    Binary,
    /// `REG_MULTI_SZ`.
    MultiString,
    /// `REG_QWORD`.
    QWord,
}

impl RegistryValueType {
    fn from_stored(value: u8) -> Result<Self> {
        Ok(match value {
            0 => Self::None,
            1 => Self::String,
            2 => Self::ExpandString,
            3 => Self::DWord,
            4 => Self::Binary,
            5 => Self::MultiString,
            6 => Self::QWord,
            _ => {
                let detail = format!("unknown registry value type {value}");
                return Err(Error::malformed(InstallerFormat::InnoSetup, detail));
            }
        })
    }
}

/// A `[Registry]` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnoRegistryValue {
    /// The hive.
    pub hive: RegistryHive,
    /// The key path, with Inno Setup constants.
    pub key: String,
    /// The value name; empty for the default value.
    pub name: String,
    /// The value type.
    pub value_type: RegistryValueType,
    /// The value data as stored: UTF-16LE text for everything except binary values.
    pub data: Vec<u8>,
    /// Flags from the script.
    pub flags: Vec<RegistryFlag>,
    /// When the value is written.
    pub conditions: Conditions,
}

impl InnoRegistryValue {
    /// The value data decoded as text (with Inno Setup constants), unless the value is binary.
    pub fn text(&self) -> Option<String> {
        (self.value_type != RegistryValueType::Binary).then(|| utf16le_to_string(&self.data))
    }
}

/// `[Registry]` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum RegistryFlag {
    CreateValueIfDoesntExist,
    UninsDeleteValue,
    UninsClearValue,
    UninsDeleteEntireKey,
    UninsDeleteEntireKeyIfEmpty,
    PreserveStringType,
    DeleteKey,
    DeleteValue,
    NoError,
    DontCreateKey,
    Bits32,
    Bits64,
}

const REGISTRY_FLAGS: &[RegistryFlag] = {
    use RegistryFlag::*;
    &[
        CreateValueIfDoesntExist,
        UninsDeleteValue,
        UninsClearValue,
        UninsDeleteEntireKey,
        UninsDeleteEntireKeyIfEmpty,
        PreserveStringType,
        DeleteKey,
        DeleteValue,
        NoError,
        DontCreateKey,
        Bits32,
        Bits64,
    ]
};

pub(super) fn read_registry_value(fields: &mut Fields<'_>) -> Result<InnoRegistryValue> {
    let key = fields.string()?;
    let name = fields.string()?;
    let data = fields.raw_string()?.to_vec();
    let conditions = Conditions::read(fields)?;
    fields.skip_windows_version_range()?;
    let hive = RegistryHive::from_stored(fields.u32()?);
    fields.skip(2)?; // permission index
    let value_type = RegistryValueType::from_stored(fields.u8()?)?;
    let flags = fields.flags(REGISTRY_FLAGS)?;
    Ok(InnoRegistryValue {
        hive,
        key,
        name,
        value_type,
        data,
        flags,
        conditions,
    })
}

/// An `[Icons]` record: a shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnoShortcut {
    /// Shortcut path with Inno Setup constants, e.g. `{group}\Holley EFI`.
    pub name: String,
    /// Target path with Inno Setup constants.
    pub target: String,
    /// Command-line parameters.
    pub parameters: String,
    /// Working directory.
    pub working_dir: String,
    /// Icon file.
    pub icon_file: String,
    /// Description shown as a tooltip.
    pub comment: String,
    /// When the shortcut is created.
    pub conditions: Conditions,
}

pub(super) fn read_shortcut(fields: &mut Fields<'_>, version: InnoVersion) -> Result<InnoShortcut> {
    let name = fields.string()?;
    let target = fields.string()?;
    let parameters = fields.string()?;
    let working_dir = fields.string()?;
    let icon_file = fields.string()?;
    let comment = fields.string()?;
    let conditions = Conditions::read(fields)?;
    fields.skip_strings(1)?; // AppUserModelID
    if version >= InnoVersion::V6_1_0 {
        fields.skip(16)?; // toast activator CLSID
    }
    fields.skip_windows_version_range()?;
    fields.skip(4 + 4 + 1 + 2)?; // icon index, show command, close on exit, hotkey
    // NeverUninstall, CreateOnlyIfFileExists, UseAppPaths, [FolderShortcut],
    // ExcludeFromShowInNewInstall, PreventPinning, [HasAppUserModelToastActivatorCLSID]
    let flag_count = 5
        + usize::from(version < InnoVersion::V6_3_0)
        + usize::from(version >= InnoVersion::V6_1_0);
    fields.skip_flags(flag_count)?;
    Ok(InnoShortcut {
        name,
        target,
        parameters,
        working_dir,
        icon_file,
        comment,
        conditions,
    })
}

/// A `[Run]` or `[UninstallRun]` record: a program to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnoRunEntry {
    /// The program, with Inno Setup constants.
    pub filename: String,
    /// Command-line parameters.
    pub parameters: String,
    /// Working directory.
    pub working_dir: String,
    /// Description shown for post-install entries.
    pub description: String,
    /// The shell verb, for `shellexec` entries.
    pub verb: String,
    /// Flags from the script.
    pub flags: Vec<RunFlag>,
    /// When the program runs.
    pub conditions: Conditions,
}

/// `[Run]` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum RunFlag {
    ShellExec,
    SkipIfDoesntExist,
    PostInstall,
    Unchecked,
    SkipIfSilent,
    SkipIfNotSilent,
    HideWizard,
    Bits32,
    Bits64,
    RunAsOriginalUser,
    DontLogParameters,
    LogOutput,
}

fn run_flags(version: InnoVersion) -> Vec<RunFlag> {
    use RunFlag::*;
    let mut flags = vec![
        ShellExec,
        SkipIfDoesntExist,
        PostInstall,
        Unchecked,
        SkipIfSilent,
        SkipIfNotSilent,
        HideWizard,
        Bits32,
        Bits64,
        RunAsOriginalUser,
    ];
    if version >= InnoVersion::V6_1_0 {
        flags.push(DontLogParameters);
    }
    if version >= InnoVersion::V6_3_0 {
        flags.push(LogOutput);
    }
    flags
}

pub(super) fn read_run_entry(
    fields: &mut Fields<'_>,
    version: InnoVersion,
) -> Result<InnoRunEntry> {
    let filename = fields.string()?;
    let parameters = fields.string()?;
    let working_dir = fields.string()?;
    fields.skip_strings(2)?; // RunOnceId, status message
    let verb = fields.string()?;
    let description = fields.string()?;
    let conditions = Conditions::read(fields)?;
    fields.skip_windows_version_range()?;
    fields.skip(4 + 1)?; // show command, wait condition
    let flags = fields.flags(&run_flags(version))?;
    Ok(InnoRunEntry {
        filename,
        parameters,
        working_dir,
        description,
        verb,
        flags,
        conditions,
    })
}

// Records that are skipped. Each comment lists the fields being skipped.

pub(super) fn skip_language(fields: &mut Fields<'_>) -> Result<()> {
    // Name, language name, four font names, data, license, info before, info after.
    fields.skip_strings(10)?;
    fields.skip(4 + 4 * 4 + 1) // language ID, four font sizes, right-to-left
}

pub(super) fn skip_message(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(2)?; // name, value
    fields.skip(4) // language index
}

pub(super) fn skip_permission(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(1) // access control entries
}

pub(super) fn skip_type(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(4)?; // name, description, languages, check
    fields.skip_windows_version_range()?;
    fields.skip_flags(1)?; // CustomSetupType
    fields.skip(1 + 8) // setup type, size
}

pub(super) fn skip_component(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(5)?; // name, description, types, languages, check
    fields.skip(8 + 4 + 1)?; // extra disk space, level, used
    fields.skip_windows_version_range()?;
    fields.skip_flags(5)?; // Fixed, Restart, DisableNoUninstallWarning, Exclusive, DontInheritCheck
    fields.skip(8) // size
}

pub(super) fn skip_task(fields: &mut Fields<'_>) -> Result<()> {
    // Name, description, group description, components, languages, check.
    fields.skip_strings(6)?;
    fields.skip(4 + 1)?; // level, used
    fields.skip_windows_version_range()?;
    fields.skip_flags(5) // Exclusive, Unchecked, Restart, CheckedOnce, DontInheritCheck
}

pub(super) fn skip_directory(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(1 + 6)?; // name, conditions
    fields.skip(4)?; // attributes
    fields.skip_windows_version_range()?;
    fields.skip(2)?; // permission index
    // NeverUninstall, DeleteAfterInstall, AlwaysUninstall, SetNtfsCompression, UnsetNtfsCompression
    fields.skip_flags(5)
}

pub(super) fn skip_ini_entry(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(4 + 6)?; // file, section, key, value, conditions
    fields.skip_windows_version_range()?;
    // CreateKeyIfDoesntExist, UninsDeleteEntry, UninsDeleteEntireSection,
    // UninsDeleteSectionIfEmpty, HasValue
    fields.skip_flags(5)
}

pub(super) fn skip_delete_entry(fields: &mut Fields<'_>) -> Result<()> {
    fields.skip_strings(1 + 6)?; // name, conditions
    fields.skip_windows_version_range()?;
    fields.skip(1) // target type
}
