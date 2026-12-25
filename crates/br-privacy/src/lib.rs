//! Finds private information in the text of a recording: addresses, numbers,
//! passwords and keys. Everything happens on this computer.
//!
//! - [`Reader`]: the words of a picture, and where they are.
//! - [`mod@find`]: which of them are private.
//! - [`follow`]: where each one is from picture to picture.
//!
//! It can miss some: what it finds is proposed to the user, who decides.

pub mod find;
pub mod follow;
#[cfg(target_os = "linux")]
mod model;
mod reader;

use br_core::ErrorCode;

pub use find::{Kind, find};
pub use follow::{Finding, Follower, Spot};
pub use reader::Reader;

/// Left, top, right and bottom, in parts of the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area(pub [f64; 4]);

impl Area {
    /// The smallest one with both.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
        Self([a.min(e), b.min(f), c.max(g), d.max(h)])
    }

    /// Whether each side is about where the other's is.
    pub fn is_near(self, other: Self) -> bool {
        self.0.iter().zip(other.0).all(|(a, b)| (a - b).abs() < 0.004)
    }

    fn touches(self, other: Self) -> bool {
        let ([a, b, c, d], [e, f, g, h]) = (self.0, other.0);
        a < g && e < c && b < h && f < d
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    pub text: String,
    pub area: Area,
}

/// The words of a line, from left to right.
pub type Line = Vec<Word>;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PrivacyError {
    #[error("downloading what reads the text: {0}")]
    Model(String),
    #[error("Windows has no text recognition for your languages. Add one in Settings > Time & language > Language")]
    NoLanguage,
    #[error("reading the text: {0}")]
    Os(String),
}

impl PrivacyError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::NoLanguage => ErrorCode::Unsupported,
            Self::Model(_) | Self::Os(_) => ErrorCode::Os,
        }
    }
}
