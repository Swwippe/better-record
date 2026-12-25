//! Webcams: Media Foundation and DirectShow on Windows, V4L2 on Linux,
//! AVFoundation on macOS. Each gives its pictures in the form that the
//! encoder of its system takes.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

use br_core::{MonoTime, PhysicalSize};

#[cfg(target_os = "linux")]
pub use self::linux::{open_webcam, webcams};
#[cfg(target_os = "macos")]
pub use self::macos::{ask_permission, open_webcam, webcams};
use crate::CodecError;
#[cfg(windows)]
pub use crate::mf::{open_webcam, webcams};

/// A picture of a webcam, as large as [`PictureSource::size`].
#[cfg(windows)]
pub type Image = windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
/// A picture of a webcam, as large as [`PictureSource::size`].
#[cfg(target_os = "macos")]
pub type Image = objc2_core_video::CVPixelBuffer;
/// A picture of a webcam, as large as [`PictureSource::size`]: rows of BGRX
/// pixels without space between them.
#[cfg(target_os = "linux")]
pub type Image = [u8];

/// What the pictures are made with.
#[cfg(windows)]
pub type Device = std::sync::Arc<br_capture::wgc::D3D11Device>;
/// What the pictures are made with: nothing here.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub struct Device;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebcamInfo {
    pub id: String,
    pub name: String,
}

/// Pictures that come one after the other, with the time each was taken.
pub trait PictureSource {
    fn size(&self) -> PhysicalSize;
    fn fps(&self) -> u32;
    /// Waits for the next picture; `None` when this one was not usable.
    fn next_picture(&mut self) -> Result<Option<(&Image, MonoTime)>, CodecError>;
}

impl<S: PictureSource + ?Sized> PictureSource for Box<S> {
    fn size(&self) -> PhysicalSize {
        (**self).size()
    }

    fn fps(&self) -> u32 {
        (**self).fps()
    }

    fn next_picture(&mut self) -> Result<Option<(&Image, MonoTime)>, CodecError> {
        (**self).next_picture()
    }
}

/// The system asks the user whether the camera may be used: nothing to do here.
#[cfg(not(target_os = "macos"))]
pub fn ask_permission() -> Result<(), CodecError> {
    Ok(())
}

/// When a picture was taken, if the device's time is on our clock; else now.
#[cfg(unix)]
fn plausible(taken: Option<MonoTime>) -> MonoTime {
    use br_core::MonotonicClock;
    /// A device time further than this from now is not on our clock.
    const PLAUSIBLE_NS: u64 = 1_000_000_000;
    let now = br_platform::SystemClock.now();
    taken
        .filter(|t| *t <= now && now.as_nanos() - t.as_nanos() < PLAUSIBLE_NS)
        .unwrap_or(now)
}
