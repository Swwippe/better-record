//! The parts of a recording that depend on the system, under the same names.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

use std::sync::Arc;
use std::time::Duration;

use br_codec::EncoderInfo;
use br_platform::DisplayInfo;

use crate::EngineError;

#[cfg(target_os = "linux")]
pub use self::linux::CaptureInfo;
#[cfg(target_os = "linux")]
pub(crate) use self::linux::{Capture, Encoder, Frame, encode, encode_image};
#[cfg(target_os = "macos")]
pub use self::macos::CaptureInfo;
#[cfg(target_os = "macos")]
pub(crate) use self::macos::{Capture, Encoder, Frame, encode, encode_image};
#[cfg(unix)]
pub use self::unix::Adapter;
#[cfg(unix)]
pub(crate) use self::unix::{InputRecorder, avcc, prepare, webcam_device, webcam_encoder};
#[cfg(windows)]
pub use self::windows::{Adapter, CaptureInfo};
#[cfg(windows)]
pub(crate) use self::windows::{
    Capture, Encoder, Frame, InputRecorder, avcc, encode, encode_image, prepare, webcam_device, webcam_encoder,
};

/// What is ready before the clock of a recording starts.
pub(crate) struct Prepared {
    pub(crate) capture: Capture,
    pub(crate) encoder: Encoder,
    /// The least time between two frames.
    pub(crate) interval: Duration,
    pub(crate) fps: u32,
    pub(crate) open: OpenDisplay,
}

/// Opens the capture of another display, for the same encoder.
pub(crate) type OpenDisplay = Arc<dyn Fn(&DisplayInfo) -> Result<Capture, EngineError> + Send + Sync>;

/// The pixels per second that an encoder on the processor may take, for each logical
/// processor. A recent core encodes 200 to 250 million of them; an old one a
/// third of that, and most of the computer must stay free for what is recorded.
const SOFTWARE_PIXELS: u64 = 16_000_000;

/// The images per second to record. Without a graphics card that encodes, a
/// small processor cannot follow a large picture at 60: fewer images, all of
/// them recorded and evenly spaced, beat many with holes. The picture itself
/// stays as sharp.
fn sustained_fps(asked: u32, encoder: &EncoderInfo, logical_processors: usize) -> u32 {
    let wanted = encoder.encoded_size.area() * u64::from(asked);
    if encoder.hardware || wanted <= SOFTWARE_PIXELS * logical_processors as u64 {
        asked
    } else {
        asked.min(30)
    }
}

#[cfg(test)]
mod tests {
    use br_codec::{Converter, EncoderInfo, RateControl};
    use br_core::PhysicalSize;

    use super::sustained_fps;

    #[test]
    fn only_a_small_processor_alone_records_fewer_images() {
        let encoder = |hardware, w, h| EncoderInfo {
            name: String::new(),
            hardware,
            adapter_luid: None,
            gpu_input: hardware,
            asynchronous: hardware,
            converter: Converter::VideoProcessor,
            encoded_size: PhysicalSize::new(w, h),
            rate_control: RateControl::EncoderDefault,
            gop_frames: 60,
            b_frames_disabled: true,
        };
        assert_eq!(sustained_fps(60, &encoder(true, 3840, 2160), 2), 60);
        assert_eq!(sustained_fps(60, &encoder(false, 1920, 1080), 8), 60);
        assert_eq!(sustained_fps(60, &encoder(false, 1920, 1080), 4), 30);
        assert_eq!(sustained_fps(60, &encoder(false, 2560, 1440), 8), 30);
        assert_eq!(sustained_fps(24, &encoder(false, 3840, 2160), 4), 24);
    }
}
