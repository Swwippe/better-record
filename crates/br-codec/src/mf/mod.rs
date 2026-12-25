//! H.264 encoding with Media Foundation on the capture device.
//!
//! ```text
//! capture thread                         encoder thread (owns every MF object)
//! BGRA texture ──VideoProcessor──► NV12 surface (pool) ──slot index──► IMFTransform
//!                                         ▲                                │
//!                                         └── released when MF lets go ◄───┘
//! ```
//!
//! The capture side never waits: without a free NV12 surface the frame is
//! dropped and counted. Media Foundation objects are not `Send`, so they are
//! created and used on the encoder thread only.

mod aac;
mod convert;
mod decoder;
#[expect(non_snake_case, reason = "the names of COM methods")]
mod dshow;
mod encoder;
mod nvenc;
mod pool;
mod select;
mod webcam;

use std::mem::ManuallyDrop;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use br_core::MediaTime;
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFStartup};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UI4};

pub use aac::{AAC_FRAME, AAC_PRIMING, AacEncoder};
pub use convert::VideoConverter;
pub use decoder::{DecodedFrame, DecoderInfo, DecoderStats, MfH264Decoder};
pub use encoder::MfH264Encoder;
pub use webcam::{PictureSource, Webcam, WebcamInfo, open_webcam, webcams};

use br_capture::wgc::D3D11Device;

use crate::CodecError;
use crate::reader::{Decoder, Sample};

/// Reads recorded videos on the graphics card.
pub type Mp4VideoReader = crate::reader::Mp4VideoReader<MfH264Decoder>;

impl Mp4VideoReader {
    pub fn open(path: &Path, device: Arc<D3D11Device>) -> Result<Self, CodecError> {
        Self::open_with(path, |_, size| MfH264Decoder::new(device, size))
    }
}

impl Decoder for MfH264Decoder {
    type Frame = DecodedFrame;

    fn send(&mut self, sample: Sample<'_>) -> Result<(), CodecError> {
        Self::send(self, &sample.annex_b()?, sample.time, sample.duration, sample.keyframe)
    }

    fn receive(&mut self) -> Option<DecodedFrame> {
        Self::receive(self)
    }

    fn pending(&self) -> usize {
        Self::pending(self)
    }

    fn drain(&mut self) -> Result<(), CodecError> {
        Self::drain(self)
    }

    fn flush(&mut self) -> Result<(), CodecError> {
        Self::flush(self)
    }

    /// Frames that stay on the graphics card cost nothing.
    fn skip_until(&mut self, _time: MediaTime) {}

    fn time(frame: &DecodedFrame) -> MediaTime {
        frame.pts
    }
}

/// Wraps a failed Win32 / COM call with the name of the operation.
fn win32(operation: &'static str) -> impl FnOnce(windows::core::Error) -> CodecError {
    move |source| CodecError::Win32 { operation, source }
}

/// Starts Media Foundation once per process. It is never shut down: other
/// components may use it until the process exits.
fn startup() -> Result<(), CodecError> {
    static STARTED: OnceLock<Result<(), String>> = OnceLock::new();
    // SAFETY: no preconditions; MFStartup is reference counted by the OS.
    let result = STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|e| e.to_string()));
    result.clone().map_err(CodecError::WorkerStopped)
}

/// Two 32-bit values packed the way MF size and ratio attributes expect.
fn pack(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

fn variant(vt: windows::Win32::System::Variant::VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: value,
            }),
        },
    }
}

fn variant_u32(v: u32) -> VARIANT {
    variant(VT_UI4, VARIANT_0_0_0 { ulVal: v })
}
