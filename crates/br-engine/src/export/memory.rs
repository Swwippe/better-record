//! Encoding of drawn frames on Linux and macOS: read back in memory.

use std::collections::VecDeque;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use br_codec::openh264::OpenH264Encoder as Encoder;
#[cfg(target_os = "macos")]
use br_codec::videotoolbox::VideoToolboxEncoder as Encoder;
use br_codec::{EncodedPacket, EncoderConfig, EncoderInfo};
use br_core::{MediaTime, MonoTime, PhysicalSize};
use br_gpu::memory::Readback;
use br_gpu::{GpuContext, wgpu};

use crate::EngineError;

/// Frames drawn ahead of the one that is encoded.
const SLOTS: usize = 3;

pub(super) struct Encoding {
    readback: Readback,
    /// Times of the frames being read back.
    times: VecDeque<MediaTime>,
    encoder: Encoder,
    size: PhysicalSize,
}

impl Encoding {
    pub(super) fn new(gpu: &Arc<GpuContext>, size: PhysicalSize, fps: u32) -> Result<Self, EngineError> {
        Ok(Self {
            readback: Readback::new(Arc::clone(gpu), size.width, size.height, SLOTS)?,
            times: VecDeque::new(),
            encoder: Encoder::new(&EncoderConfig::new(size, fps), MonoTime::from_nanos(0))?,
            size,
        })
    }

    pub(super) fn info(&self) -> &EncoderInfo {
        self.encoder.info()
    }

    /// Queues what `frame` shows once the work submitted so far is done.
    /// `false` if `cancelled` said so meanwhile.
    pub(super) fn send(
        &mut self,
        frame: &wgpu::Texture,
        time: MediaTime,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, EngineError> {
        if self.times.len() == SLOTS && !self.encode_oldest(cancelled)? {
            return Ok(false);
        }
        self.readback.start(frame)?;
        self.times.push_back(time);
        Ok(true)
    }

    fn encode_oldest(&mut self, cancelled: &dyn Fn() -> bool) -> Result<bool, EngineError> {
        let Some(time) = self.times.pop_front() else {
            return Ok(true);
        };
        let (encoder, size) = (&mut self.encoder, self.size);
        let queued = self
            .readback
            .finish_oldest(|pixels, stride| encoder.encode_waiting(pixels, stride, size, time, cancelled))??;
        Ok(queued)
    }

    /// Packets that are ready.
    pub(super) fn packets(&mut self) -> Vec<EncodedPacket> {
        self.encoder.packets().collect()
    }

    /// The parameter sets, when the encoder gives them apart: these do not.
    #[expect(clippy::unused_self, reason = "the same call for every encoder")]
    pub(super) fn avcc(&self) -> Option<Vec<u8>> {
        None
    }

    /// The last packets; `None` if cancelled.
    pub(super) fn finish(mut self, cancelled: &dyn Fn() -> bool) -> Result<Option<Vec<EncodedPacket>>, EngineError> {
        while !self.times.is_empty() {
            if !self.encode_oldest(cancelled)? {
                return Ok(None);
            }
        }
        Ok(Some(self.encoder.finish()?.0))
    }
}
