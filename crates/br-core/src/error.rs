use std::fmt;

use serde::{Deserialize, Serialize};

/// Stable, machine-readable error category shared with the frontend.
///
/// Each crate keeps its own detailed error type and maps it to one of these
/// codes. The serialized names are part of the IPC contract: never rename one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorCode {
    /// The OS or the hardware does not support the operation.
    Unsupported,
    /// The user has not granted an OS permission (screen recording, input monitoring...).
    PermissionDenied,
    /// The requested display, window or device does not exist.
    SourceNotFound,
    /// A source disappeared while in use (window closed, monitor unplugged).
    SourceLost,
    /// File system error.
    Io,
    /// Stored data is corrupt or does not match its format.
    InvalidData,
    /// An OS call failed for a reason the user cannot act on.
    Os,
    /// The GPU was reset or removed (driver update, TDR, eGPU unplugged).
    /// Recoverable: GPU resources are rebuilt on a new device.
    DeviceLost,
    /// A bug: an invariant was violated.
    Internal,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::PermissionDenied => "permission_denied",
            Self::SourceNotFound => "source_not_found",
            Self::SourceLost => "source_lost",
            Self::Io => "io",
            Self::InvalidData => "invalid_data",
            Self::Os => "os",
            Self::DeviceLost => "device_lost",
            Self::Internal => "internal",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serialized_names_match_as_str() {
        for code in [
            ErrorCode::Unsupported,
            ErrorCode::PermissionDenied,
            ErrorCode::SourceNotFound,
            ErrorCode::SourceLost,
            ErrorCode::Io,
            ErrorCode::InvalidData,
            ErrorCode::Os,
            ErrorCode::DeviceLost,
            ErrorCode::Internal,
        ] {
            assert_eq!(serde_json::to_string(&code).unwrap(), format!("\"{}\"", code.as_str()));
        }
    }
}
