//! The error type shared by every reader in this crate.

use std::io;

use crate::InstallerFormat;

/// Convenient result alias used throughout the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Errors produced while reading or extracting an installer.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Reading the input or writing extracted files failed.
    #[error(transparent)]
    Io(io::Error),

    /// The input is not one of the formats this crate reads.
    #[error("not a recognized installer format")]
    UnrecognizedFormat,

    /// The input claims to be `format`, but its contents are inconsistent or truncated.
    #[error("malformed {format} data: {detail}")]
    Malformed {
        /// The format being read.
        format: InstallerFormat,
        /// What was wrong.
        detail: String,
    },

    /// The input is valid but uses a feature this crate does not support (yet).
    #[error("unsupported {format} feature: {detail}")]
    Unsupported {
        /// The format being read.
        format: InstallerFormat,
        /// The feature that is not supported.
        detail: String,
    },

    /// An entry name would place a file outside the extraction directory.
    #[error("refusing to extract {0:?}: the path escapes the destination directory")]
    UnsafePath(String),
}

impl Error {
    /// Builds an [`Error::Malformed`].
    pub(crate) fn malformed(format: InstallerFormat, detail: impl Into<String>) -> Self {
        Self::Malformed {
            format,
            detail: detail.into(),
        }
    }

    /// Builds an [`Error::Unsupported`].
    pub(crate) fn unsupported(format: InstallerFormat, detail: impl Into<String>) -> Self {
        Self::Unsupported {
            format,
            detail: detail.into(),
        }
    }
}

impl From<io::Error> for Error {
    /// Wraps an I/O error, unwrapping crate errors that were tunneled through
    /// an [`io::Read`] implementation (see `From<Error> for io::Error`).
    fn from(error: io::Error) -> Self {
        match error.downcast::<Error>() {
            Ok(error) => error,
            Err(error) => Self::Io(error),
        }
    }
}

impl From<Error> for io::Error {
    /// Lets decoders that implement [`io::Read`] report malformed data; the
    /// original error is recovered by `From<io::Error> for Error`.
    fn from(error: Error) -> Self {
        match error {
            Error::Io(error) => error,
            error => io::Error::new(io::ErrorKind::InvalidData, error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_errors_survive_a_round_trip_through_io_error() {
        let original = Error::malformed(InstallerFormat::Cabinet, "bad block");
        let tunneled = io::Error::from(original);
        assert_eq!(tunneled.kind(), io::ErrorKind::InvalidData);
        assert!(matches!(Error::from(tunneled), Error::Malformed { .. }));
    }
}
