//! Inno Setup data format versions.

use std::fmt;

use crate::{Error, InstallerFormat, Result};

/// The version of the setup data format, which changes with Inno Setup releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InnoVersion {
    major: u8,
    minor: u8,
    patch: u8,
    build: u8,
}

impl InnoVersion {
    pub(super) const V6_0_0: Self = Self::new(6, 0, 0, 0);
    pub(super) const V6_1_0: Self = Self::new(6, 1, 0, 0);
    pub(super) const V6_3_0: Self = Self::new(6, 3, 0, 0);
    pub(super) const V6_4_0: Self = Self::new(6, 4, 0, 0);
    pub(super) const V6_4_0_1: Self = Self::new(6, 4, 0, 1);

    const fn new(major: u8, minor: u8, patch: u8, build: u8) -> Self {
        Self {
            major,
            minor,
            patch,
            build,
        }
    }

    /// Identifies the version from the 64-byte ID that precedes the setup data.
    pub(super) fn from_setup_id(id: &[u8]) -> Result<Self> {
        let id = String::from_utf8_lossy(id);
        let id = id.trim_end_matches('\0');
        SUPPORTED_IDS
            .iter()
            .find(|(known_id, _)| *known_id == id)
            .map(|&(_, version)| version)
            .ok_or_else(|| {
                Error::unsupported(InstallerFormat::InnoSetup, format!("setup data {id:?}"))
            })
    }
}

impl fmt::Display for InnoVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if self.build != 0 {
            write!(f, ".{}", self.build)?;
        }
        Ok(())
    }
}

/// The setup data IDs this crate can read. Releases that didn't change the
/// format reuse the previous ID (6.2.x writes the 6.1.0 ID, for example).
const SUPPORTED_IDS: &[(&str, InnoVersion)] = &[
    ("Inno Setup Setup Data (6.0.0) (u)", InnoVersion::V6_0_0),
    ("Inno Setup Setup Data (6.1.0) (u)", InnoVersion::V6_1_0),
    ("Inno Setup Setup Data (6.3.0)", InnoVersion::V6_3_0),
    ("Inno Setup Setup Data (6.4.0)", InnoVersion::V6_4_0),
    ("Inno Setup Setup Data (6.4.0.1)", InnoVersion::V6_4_0_1),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn padded_id(id: &str) -> Vec<u8> {
        let mut bytes = id.as_bytes().to_vec();
        bytes.resize(64, 0);
        bytes
    }

    #[test]
    fn recognizes_supported_ids() -> Result<()> {
        let version = InnoVersion::from_setup_id(&padded_id("Inno Setup Setup Data (6.1.0) (u)"))?;
        assert_eq!(version, InnoVersion::V6_1_0);
        assert_eq!(version.to_string(), "6.1.0");
        assert_eq!(InnoVersion::V6_4_0_1.to_string(), "6.4.0.1");
        Ok(())
    }

    #[test]
    fn versions_are_ordered() {
        assert!(InnoVersion::V6_0_0 < InnoVersion::V6_1_0);
        assert!(InnoVersion::V6_4_0 < InnoVersion::V6_4_0_1);
    }

    #[test]
    fn rejects_older_and_ansi_formats() {
        for id in [
            "Inno Setup Setup Data (5.5.7) (u)",
            "Inno Setup Setup Data (5.5.7)",
            "garbage",
        ] {
            let result = InnoVersion::from_setup_id(&padded_id(id));
            assert!(matches!(result, Err(Error::Unsupported { .. })), "{id}");
        }
    }
}
