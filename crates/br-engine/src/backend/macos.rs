pub use br_capture::sck::CaptureInfo;
pub(crate) use br_capture::sck::{Frame, SckCapture as Capture};
use br_codec::Submitted;
pub(crate) use br_codec::videotoolbox::VideoToolboxEncoder as Encoder;
use br_codec::webcam::Image;
use br_core::{MonoTime, PhysicalSize};

use crate::EngineError;

/// Never waits: a busy encoder drops the frame and counts it (`false`).
pub(crate) fn encode(encoder: &mut Encoder, frame: &Frame, pts: MonoTime) -> Result<bool, EngineError> {
    Ok(encoder.encode(frame.pixels(), pts)? != Submitted::DroppedNoSlot)
}

pub(crate) fn encode_image(
    encoder: &mut Encoder,
    image: &Image,
    _: PhysicalSize,
    pts: MonoTime,
) -> Result<(), EngineError> {
    encoder.encode(image, pts)?;
    Ok(())
}
