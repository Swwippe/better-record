//! H.264 decoding on the processor.

use std::collections::VecDeque;

use br_core::{MediaTime, PhysicalSize};
use openh264::decoder::{DecodedYUV, Decoder as Inner, DecoderConfig, Flush};
use openh264::formats::YUVSource;

use crate::CodecError;
use crate::picture::Picture;
use crate::reader::{Decoder, Mp4VideoReader, Sample};

/// Reads recorded videos.
pub type VideoReader = Mp4VideoReader<OpenH264Decoder>;

impl VideoReader {
    pub fn open(path: &std::path::Path) -> Result<Self, CodecError> {
        Self::open_with(path, |_, _| OpenH264Decoder::new())
    }
}

pub struct OpenH264Decoder {
    decoder: Inner,
    ready: VecDeque<Picture>,
    skip_until: MediaTime,
}

impl std::fmt::Debug for OpenH264Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenH264Decoder")
            .field("ready", &self.ready)
            .finish_non_exhaustive()
    }
}

#[expect(clippy::needless_pass_by_value, reason = "given to map_err")]
fn failed(e: openh264::Error) -> CodecError {
    CodecError::Container(format!("OpenH264: {e}"))
}

impl OpenH264Decoder {
    pub fn new() -> Result<Self, CodecError> {
        // Our videos have no B-frames: OpenH264 need not keep a picture to see
        // whether another comes before it.
        let config = DecoderConfig::new().flush_after_decode(Flush::Flush);
        Ok(Self {
            decoder: Inner::with_api_config(super::library::api()?, config).map_err(failed)?,
            ready: VecDeque::new(),
            skip_until: MediaTime::ZERO,
        })
    }

    /// The same call for every decoder.
    pub fn is_hardware(&self) -> bool {
        false
    }
}

impl Decoder for OpenH264Decoder {
    type Frame = Picture;

    fn send(&mut self, sample: Sample<'_>) -> Result<(), CodecError> {
        let decoded = self.decoder.decode(&sample.annex_b()?).map_err(failed)?;
        let decoded = decoded
            .ok_or_else(|| CodecError::Container(format!("no picture could be decoded at {:?}", sample.time)))?;
        if sample.time >= self.skip_until {
            self.ready.push_back(picture(&decoded, sample.time)?);
        }
        Ok(())
    }

    fn receive(&mut self) -> Option<Picture> {
        self.ready.pop_front()
    }

    fn pending(&self) -> usize {
        self.ready.len()
    }

    /// Nothing is ever left inside.
    fn drain(&mut self) -> Result<(), CodecError> {
        Ok(())
    }

    fn flush(&mut self) -> Result<(), CodecError> {
        self.ready.clear();
        Ok(())
    }

    fn skip_until(&mut self, time: MediaTime) {
        self.skip_until = time;
    }

    fn time(frame: &Picture) -> MediaTime {
        frame.time
    }
}

/// Copies the picture, its two colours together.
fn picture(decoded: &DecodedYUV<'_>, time: MediaTime) -> Result<Picture, CodecError> {
    let (width, height) = decoded.dimensions();
    let (luma_stride, u_stride, v_stride) = decoded.strides();
    let side = |v: usize| u32::try_from(v).map_err(|_| CodecError::Unsupported("a video this large"));
    let mut chroma = vec![0; width.div_ceil(2) * 2 * height.div_ceil(2)];
    let rows = decoded.u().chunks(u_stride).zip(decoded.v().chunks(v_stride));
    for (to, (u, v)) in chroma.chunks_exact_mut(width.div_ceil(2) * 2).zip(rows) {
        for (to, (u, v)) in to.chunks_exact_mut(2).zip(u.iter().zip(v)) {
            to.copy_from_slice(&[*u, *v]);
        }
    }
    Ok(Picture {
        time,
        size: PhysicalSize::new(side(width)?, side(height)?),
        luma: decoded.y().to_vec(),
        luma_stride: side(luma_stride)?,
        chroma,
        chroma_stride: side(width.div_ceil(2) * 2)?,
    })
}
