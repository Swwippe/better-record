//! The `.brec` project bundle: versioned `project.json` schema and migrations, the
//! binary `input.bin` event log, and atomic writes.

#![forbid(unsafe_code)]

pub mod bundle;
pub mod color;
pub mod drawing;
pub mod error;
pub mod ids;
pub mod input_log;
pub mod path;
pub mod schema;
pub mod timeline;
pub mod tracks;

pub use bundle::{Bundle, parse_project, write_atomically};
pub use color::Color;
pub use error::ProjectError;
pub use ids::{ItemId, ProjectId, SegmentId};
pub use path::BundlePath;
pub use schema::{Project, SCHEMA_VERSION};
pub use timeline::Timeline;
