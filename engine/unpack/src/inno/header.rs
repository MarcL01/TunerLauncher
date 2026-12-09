//! The setup header: the first record of the setup block.
//!
//! The header holds the application's identity, the number of records of each
//! type that follow it, and installer-wide settings such as the compression
//! method. Only the fields TunerLauncher uses are kept; the rest are skipped
//! with a note of what they are.

use super::InnoVersion;
use super::fields::Fields;
use crate::{Error, InstallerFormat, Result};

/// How file data is compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// Not compressed.
    Stored,
    /// zlib (not supported).
    Zlib,
    /// bzip2 (not supported).
    Bzip2,
    /// LZMA.
    Lzma1,
    /// LZMA2.
    Lzma2,
}

impl Compression {
    fn from_stored(value: u8) -> Result<Self> {
        Ok(match value {
            0 => Self::Stored,
            1 => Self::Zlib,
            2 => Self::Bzip2,
            3 => Self::Lzma1,
            4 => Self::Lzma2,
            _ => {
                let detail = format!("unknown compression method {value}");
                return Err(Error::malformed(InstallerFormat::InnoSetup, detail));
            }
        })
    }
}

/// The number of records of each type in the setup block.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct RecordCounts {
    pub languages: usize,
    pub messages: usize,
    pub permissions: usize,
    pub types: usize,
    pub components: usize,
    pub tasks: usize,
    pub directories: usize,
    pub files: usize,
    pub data_entries: usize,
    pub icons: usize,
    pub ini_entries: usize,
    pub registry_entries: usize,
    pub delete_entries: usize,
    pub uninstall_delete_entries: usize,
    pub run_entries: usize,
    pub uninstall_run_entries: usize,
}

/// The parts of the setup header TunerLauncher uses.
#[derive(Debug, Clone)]
pub(super) struct SetupHeader {
    pub app_name: String,
    pub app_versioned_name: String,
    pub app_id: String,
    pub app_publisher: String,
    pub app_version: String,
    pub default_dir_name: String,
    pub counts: RecordCounts,
    pub compression: Compression,
    pub encryption_used: bool,
}

/// Header flags, in storage order for Inno Setup 6.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderFlag {
    DisableStartupPrompt,
    CreateAppDir,
    AllowNoIcons,
    AlwaysRestart,
    AlwaysUsePersonalGroup,
    WindowVisible,
    WindowShowCaption,
    WindowResizable,
    WindowStartMaximized,
    EnableDirDoesntExistWarning,
    Password,
    AllowRootDirectory,
    DisableFinishedPage,
    UsePreviousAppDir,
    BackColorHorizontal,
    UsePreviousGroup,
    UpdateUninstallLogAppName,
    UsePreviousSetupType,
    DisableReadyMemo,
    AlwaysShowComponentsList,
    FlatComponentsList,
    ShowComponentSizes,
    UsePreviousTasks,
    DisableReadyPage,
    AlwaysShowDirOnReadyPage,
    AlwaysShowGroupOnReadyPage,
    AllowUncPath,
    UserInfoPage,
    UsePreviousUserInfo,
    UninstallRestartComputer,
    RestartIfNeededByRun,
    ShowTasksTreeLines,
    AllowCancelDuringInstall,
    WizardImageStretch,
    AppendDefaultDirName,
    AppendDefaultGroupName,
    EncryptionUsed,
    SetupLogging,
    SignedUninstaller,
    UsePreviousLanguage,
    DisableWelcomePage,
    CloseApplications,
    RestartApplications,
    AllowNetworkDrive,
    ForceCloseApplications,
    AppNameHasConsts,
    UsePreviousPrivileges,
    WizardResizable,
    UninstallLogging,
}

/// The header flags stored by `version`, in order.
fn header_flags(version: InnoVersion) -> Vec<HeaderFlag> {
    use HeaderFlag::*;
    let has_window_flags = version < InnoVersion::V6_4_0_1;

    let mut flags = vec![
        DisableStartupPrompt,
        CreateAppDir,
        AllowNoIcons,
        AlwaysRestart,
        AlwaysUsePersonalGroup,
    ];
    if has_window_flags {
        flags.extend([
            WindowVisible,
            WindowShowCaption,
            WindowResizable,
            WindowStartMaximized,
        ]);
    }
    flags.extend([
        EnableDirDoesntExistWarning,
        Password,
        AllowRootDirectory,
        DisableFinishedPage,
        UsePreviousAppDir,
    ]);
    if has_window_flags {
        flags.push(BackColorHorizontal);
    }
    flags.extend([
        UsePreviousGroup,
        UpdateUninstallLogAppName,
        UsePreviousSetupType,
        DisableReadyMemo,
        AlwaysShowComponentsList,
        FlatComponentsList,
        ShowComponentSizes,
        UsePreviousTasks,
        DisableReadyPage,
        AlwaysShowDirOnReadyPage,
        AlwaysShowGroupOnReadyPage,
        AllowUncPath,
        UserInfoPage,
        UsePreviousUserInfo,
        UninstallRestartComputer,
        RestartIfNeededByRun,
        ShowTasksTreeLines,
        AllowCancelDuringInstall,
        WizardImageStretch,
        AppendDefaultDirName,
        AppendDefaultGroupName,
        EncryptionUsed,
        SetupLogging,
        SignedUninstaller,
        UsePreviousLanguage,
        DisableWelcomePage,
        CloseApplications,
        RestartApplications,
        AllowNetworkDrive,
        ForceCloseApplications,
        AppNameHasConsts,
        UsePreviousPrivileges,
        WizardResizable,
    ]);
    if version >= InnoVersion::V6_3_0 {
        flags.push(UninstallLogging);
    }
    flags
}

/// Reads the setup header from the start of the setup block.
pub(super) fn read_header(fields: &mut Fields<'_>, version: InnoVersion) -> Result<SetupHeader> {
    let app_name = fields.string()?;
    let app_versioned_name = fields.string()?;
    let app_id = fields.string()?;
    fields.skip_strings(1)?; // copyright
    let app_publisher = fields.string()?;
    fields.skip_strings(4)?; // publisher URL, support phone, support URL, updates URL
    let app_version = fields.string()?;
    let default_dir_name = fields.string()?;
    // Default group name, base file name, uninstall files directory, uninstall
    // name and icon, app mutex, default user name, organisation and serial,
    // readme, contact, comments, modify path, CreateUninstallRegKey,
    // Uninstallable, CloseApplicationsFilter, setup mutex, ChangesEnvironment
    // and ChangesAssociations.
    fields.skip_strings(19)?;
    if version >= InnoVersion::V6_3_0 {
        fields.skip_strings(2)?; // architecture expressions
    }
    fields.skip_strings(4)?; // license text, info before, info after, compiled [Code]

    let counts = read_record_counts(fields)?;

    fields.skip_windows_version_range()?;
    if version < InnoVersion::V6_4_0_1 {
        fields.skip(4 + 4)?; // background colors
    }
    fields.skip(1 + 4 + 4 + 1)?; // wizard style, resize percentages, image alpha format
    if version >= InnoVersion::V6_4_0 {
        fields.skip(4 + 44)?; // password check value and key derivation salt
    } else {
        fields.skip(20 + 8)?; // password SHA-1 and salt
    }
    fields.skip(8 + 4)?; // extra disk space, slices per disk
    fields.skip(1 + 1 + 1)?; // uninstall log mode, DirExistsWarning, PrivilegesRequired
    fields.skip_flags(2)?; // PrivilegesRequiredOverridesAllowed
    fields.skip(1 + 1)?; // ShowLanguageDialog, LanguageDetectionMethod
    let compression = Compression::from_stored(fields.u8()?)?;
    if version < InnoVersion::V6_3_0 {
        fields.skip_flags(5)?; // ArchitecturesAllowed
        fields.skip_flags(5)?; // ArchitecturesInstallIn64BitMode
    }
    fields.skip(1 + 1 + 8)?; // DisableDirPage, DisableProgramGroupPage, uninstall display size
    let flags = fields.flags(&header_flags(version))?;

    Ok(SetupHeader {
        app_name,
        app_versioned_name,
        app_id,
        app_publisher,
        app_version,
        default_dir_name,
        counts,
        compression,
        encryption_used: flags.contains(&HeaderFlag::EncryptionUsed),
    })
}

fn read_record_counts(fields: &mut Fields<'_>) -> Result<RecordCounts> {
    let mut count = || Ok::<_, Error>(fields.u32()? as usize);
    Ok(RecordCounts {
        languages: count()?,
        messages: count()?,
        permissions: count()?,
        types: count()?,
        components: count()?,
        tasks: count()?,
        directories: count()?,
        files: count()?,
        data_entries: count()?,
        icons: count()?,
        ini_entries: count()?,
        registry_entries: count()?,
        delete_entries: count()?,
        uninstall_delete_entries: count()?,
        run_entries: count()?,
        uninstall_run_entries: count()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_count_tracks_the_format_version() {
        assert_eq!(header_flags(InnoVersion::V6_1_0).len(), 48);
        assert_eq!(header_flags(InnoVersion::V6_3_0).len(), 49);
        assert_eq!(header_flags(InnoVersion::V6_4_0_1).len(), 44);
    }
}
