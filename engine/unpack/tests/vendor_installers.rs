//! Tests against the real vendor installers.
//!
//! The installers can't be redistributed, so these tests only run when the
//! environment points at copies downloaded from the vendors:
//!
//! ```sh
//! TL_HALTECH_INSTALLER=/path/to/NexusInstallPackageWeb.exe \
//! TL_HOLLEY_INSTALLER=/path/to/HolleyEFI_Setup.exe \
//! cargo test -p tl-unpack --test vendor_installers -- --nocapture
//! ```
//!
//! Without the variables, each test prints a note and passes.

use std::path::{Path, PathBuf};

use tl_unpack::advinst::Bundle;
use tl_unpack::inno::InnoSetup;
use tl_unpack::msi::MsiPackage;
use tl_unpack::sevenz::SevenZipArchive;
use tl_unpack::{Installer, InstallerFormat, Result};

fn installer_from_env(variable: &str) -> Option<PathBuf> {
    let path = std::env::var_os(variable).map(PathBuf::from);
    if path.is_none() {
        eprintln!("skipping: set {variable} to a vendor installer to run this test");
    }
    path
}

fn file_size(path: &Path) -> Result<u64> {
    Ok(std::fs::metadata(path)?.len())
}

#[test]
fn haltech_bundle_unpacks_down_to_the_nsp_application() -> Result<()> {
    let Some(installer) = installer_from_env("TL_HALTECH_INSTALLER") else {
        return Ok(());
    };
    assert_eq!(
        tl_unpack::detect_format(&installer)?,
        InstallerFormat::AdvancedInstaller
    );

    let mut bundle = Bundle::open(&installer)?;
    let names: Vec<&str> = bundle
        .bundle_entries()
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    eprintln!("bundle payloads: {names:#?}");
    assert_eq!(names.len(), 10);
    assert!(names.contains(&"NSPSetup_v1.49.2.msi"));

    let work = tempfile::tempdir()?;
    let summary = bundle.extract_all(work.path())?;
    assert_eq!(summary.files_written, 10);
    assert!(summary.skipped.is_empty(), "{:?}", summary.skipped);

    // The NSP package: 1,612 files in one embedded MSZIP cabinet.
    let msi_path = work.path().join("NSPSetup_v1.49.2.msi");
    let mut package = MsiPackage::open(&msi_path)?;
    eprintln!(
        "NSP product version: {:?}",
        package.property("ProductVersion")
    );
    assert_eq!(package.files().len(), 1612);
    let nsp = package
        .files()
        .iter()
        .find(|file| file.install_path.ends_with("/NSP.exe"))
        .expect("NSP.exe is in the package");
    eprintln!("NSP.exe installs to {}", nsp.install_path);
    let nsp_path = nsp.install_path.clone();

    let msi_output = work.path().join("nsp");
    let summary = package.extract_all(&msi_output)?;
    eprintln!(
        "NSP: {} files, {} bytes, {} skipped",
        summary.files_written,
        summary.bytes_written,
        summary.skipped.len()
    );
    for skipped in &summary.skipped {
        eprintln!("  skipped {}: {}", skipped.path, skipped.reason);
    }
    assert_eq!(file_size(&msi_output.join(&nsp_path))?, 173_096);

    // The web package's FILES.7z: a single LZMA2 folder.
    let archive_path = work.path().join("1A352B1/FILES.7z");
    assert_eq!(
        tl_unpack::detect_format(&archive_path)?,
        InstallerFormat::SevenZip
    );
    let mut archive = SevenZipArchive::open(&archive_path)?;
    let entries = archive.entries();
    eprintln!("FILES.7z: {} files", entries.len());
    let summary = archive.extract_all(&work.path().join("files"))?;
    assert_eq!(summary.files_written, entries.len());
    assert_eq!(
        summary.bytes_written,
        entries.iter().map(|entry| entry.size).sum::<u64>()
    );
    Ok(())
}

#[test]
fn holley_installer_unpacks_with_verified_checksums() -> Result<()> {
    let Some(installer) = installer_from_env("TL_HOLLEY_INSTALLER") else {
        return Ok(());
    };
    assert_eq!(
        tl_unpack::detect_format(&installer)?,
        InstallerFormat::InnoSetup
    );

    let mut setup = InnoSetup::open(&installer)?;
    eprintln!(
        "{} {} by {} (Inno Setup {}, {:?}), {} files, {} registry values, {} shortcuts, {} run entries",
        setup.app_name(),
        setup.app_version(),
        setup.app_publisher(),
        setup.version(),
        setup.compression(),
        setup.files().len(),
        setup.registry_values().len(),
        setup.shortcuts().len(),
        setup.run_entries().len(),
    );
    for run in setup.run_entries() {
        eprintln!("  run {} {}", run.filename, run.parameters);
    }

    // Every stored file is checked against its SHA-1 while extracting.
    let output = tempfile::tempdir()?;
    let summary = setup.extract_all(output.path())?;
    eprintln!(
        "{} files, {} bytes, {} skipped",
        summary.files_written,
        summary.bytes_written,
        summary.skipped.len()
    );
    for skipped in &summary.skipped {
        eprintln!("  skipped {}: {}", skipped.path, skipped.reason);
    }
    assert!(summary.files_written > 0);
    assert_eq!(
        file_size(&output.path().join("{app}/Holley.exe"))?,
        30_081_968
    );
    Ok(())
}
