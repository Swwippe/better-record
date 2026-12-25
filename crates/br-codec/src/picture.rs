//! A decoded picture in memory, for the systems whose decoder gives one.

use br_core::{MediaTime, PhysicalSize};

/// An NV12 picture: `size.width x size.height` luma, then a quarter as many
/// pairs of chroma.
#[derive(Clone, PartialEq, Eq)]
pub struct Picture {
    pub time: MediaTime,
    /// Even.
    pub size: PhysicalSize,
    pub luma: Vec<u8>,
    /// Bytes from a row of `luma` to the next.
    pub luma_stride: u32,
    pub chroma: Vec<u8>,
    pub chroma_stride: u32,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({:?} at {:?})", self.size, self.time)
    }
}
