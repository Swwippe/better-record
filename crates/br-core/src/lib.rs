//! Platform-independent foundation types: monotonic timestamps, physical and logical
//! geometry, identifiers and the stable error codes shared with the frontend.

#![forbid(unsafe_code)]

pub mod error;
pub mod geometry;
pub mod ids;
pub mod time;

pub use error::ErrorCode;
pub use geometry::{LogicalSize, PhysicalPoint, PhysicalRect, PhysicalSize, ScaleFactor};
pub use ids::{DisplayId, WindowId};
pub use time::{MediaTime, MonoTime, MonotonicClock};
