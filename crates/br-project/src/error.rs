use std::io;
use std::path::{Path, PathBuf};

use br_core::ErrorCode;

use crate::input_log::InputLogError;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProjectError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("project file is not valid JSON or does not match the schema: {0}")]
    Json(#[from] serde_json::Error),
    #[error("project file has no schema_version")]
    MissingSchemaVersion,
    #[error("project was created by a newer version of Better Record (schema {found}, supported {supported})")]
    TooNew { found: u64, supported: u32 },
    #[error("project schema version {0} is not supported")]
    UnsupportedVersion(u64),
    #[error("project is invalid:\n  {}", .0.join("\n  "))]
    Invalid(Vec<String>),
    #[error("{} is not a project bundle: {reason}", path.display())]
    NotABundle { path: PathBuf, reason: &'static str },
    #[error("{} already exists", .0.display())]
    AlreadyExists(PathBuf),
    #[error(transparent)]
    InputLog(#[from] InputLogError),
}

impl ProjectError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Io { source, .. } if source.kind() == io::ErrorKind::PermissionDenied => ErrorCode::PermissionDenied,
            Self::Io { source, .. } if source.kind() == io::ErrorKind::NotFound => ErrorCode::SourceNotFound,
            Self::Io { .. } | Self::AlreadyExists(_) => ErrorCode::Io,
            Self::TooNew { .. } | Self::UnsupportedVersion(_) => ErrorCode::Unsupported,
            Self::NotABundle { .. } => ErrorCode::SourceNotFound,
            Self::Json(_) | Self::MissingSchemaVersion | Self::Invalid(_) | Self::InputLog(_) => ErrorCode::InvalidData,
        }
    }
}

/// Attaches `path` to an I/O error.
pub(crate) fn at(path: &Path) -> impl FnOnce(io::Error) -> ProjectError + '_ {
    move |source| ProjectError::Io {
        path: path.to_path_buf(),
        source,
    }
}
