//! The one error type the frontend sees.

use br_core::ErrorCode;
use serde::Serialize;
use specta::Type;

/// A failed command or background operation. `code` is a stable
/// `br_core::ErrorCode` name the UI can branch on; `message` is for people.
#[derive(Debug, Clone, Serialize, Type, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{message} [{code}]")]
pub struct AppError {
    pub code: String,
    pub message: String,
}

impl AppError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str().to_owned(),
            message: message.into(),
        }
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}

macro_rules! from_coded {
    ($($ty:ty),* $(,)?) => {
        $(impl From<$ty> for AppError {
            fn from(e: $ty) -> Self {
                Self::new(e.code(), e.to_string())
            }
        })*
    };
}

from_coded!(
    br_gpu::GpuError,
    br_platform::PlatformError,
    br_project::ProjectError,
    br_render::RenderError,
);

from_coded!(
    br_audio::AudioError,
    br_engine::EngineError,
    br_capture::CaptureError,
    br_codec::CodecError,
    br_share::ShareError,
    br_speech::SpeechError,
);

impl From<tauri::Error> for AppError {
    fn from(e: tauri::Error) -> Self {
        Self::internal(e.to_string())
    }
}

impl From<br_project::input_log::InputLogError> for AppError {
    fn from(e: br_project::input_log::InputLogError) -> Self {
        Self::new(ErrorCode::InvalidData, e.to_string())
    }
}
