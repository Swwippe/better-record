//! The compositor: WGSL passes, spring-driven camera, cursor rendering. The same
//! graph serves the live preview and the deterministic export.
//!
//! v0 (ADR 0009):
//! - [`mapping`]: desktop positions (input log) to video pixels, through the
//!   capture geometry over time and the encoder's placement.
//! - [`cursor`]: the pointer's position (raw or smoothed) and shape over time.
//! - [`cursor_art`] and [`cursors`]: vector re-drawings of standard cursors,
//!   captured bitmaps for the others, premultiplied in linear light.
//! - [`layout`]: the video on the canvas (padding, corner radius, shadow).
//! - [`camera`] and [`autozoom`]: zooms simulated by springs, and where to
//!   put them (ADR 0012).
//! - [`reframe`]: the part of the video seen on a canvas of another shape.
//! - [`lens`]: zooms drawn as a magnifying glass.
//! - [`ink`]: lines drawn with the mouse.
//! - [`label`] and [`keys`]: text on the video.
//! - [`recording`]: all of these at one time, for one frame.
//! - [`typing`]: when and where text was typed.
//! - [`wallpapers`]: the pictures that come with the app.
//! - [`compositor`]: background, analytic shadow, rounded video and
//!   cursor, on any sRGB target (off-screen texture or swapchain).
//!
//! The video frame comes in as RGBA from the playback pipeline, where NV12
//! BT.709 limited range is converted (`br_gpu::yuv`).

#![forbid(unsafe_code)]

pub mod autozoom;
pub mod camera;
pub mod compositor;
pub mod cursor;
pub mod cursor_art;
pub mod cursors;
pub mod ink;
pub mod keys;
pub mod label;
pub mod layout;
pub mod lens;
pub mod mapping;
pub mod recording;
pub mod reframe;
mod switch;
pub mod typing;
pub mod wallpapers;
pub mod webcam;

use br_core::ErrorCode;

pub use compositor::{ClickDraw, Compositor, CursorDraw, Extras, Scene};

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RenderError {
    #[error("cannot read a cursor image: {0}")]
    Image(String),
    #[error("not supported by the renderer: {0}")]
    Unsupported(&'static str),
    #[error(transparent)]
    Gpu(#[from] br_gpu::GpuError),
}

impl RenderError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Image(_) => ErrorCode::InvalidData,
            Self::Unsupported(_) => ErrorCode::Unsupported,
            Self::Gpu(e) => e.code(),
        }
    }
}
