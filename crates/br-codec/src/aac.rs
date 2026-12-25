//! AAC-LC encoding of an exported video's sound, in Rust, where the system
//! has no encoder of its own that is always there. Same shape as the Media
//! Foundation one.

use oxideav_aac::encoder::{EncoderConfig, StreamEncoder};

use crate::CodecError;

/// Samples (per channel) in a packet.
pub const AAC_FRAME: usize = 1024;
/// Samples a decoder gives before the first real one.
pub const AAC_PRIMING: u32 = AAC_FRAME as u32;
/// Bits per second.
const BITRATE: u32 = 192_000;

pub struct AacEncoder {
    encoder: StreamEncoder,
    config: Vec<u8>,
    channels: usize,
    /// Samples that do not fill a packet yet.
    waiting: Vec<i16>,
}

impl std::fmt::Debug for AacEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AacEncoder")
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

fn failed(e: oxideav_aac::Error) -> CodecError {
    CodecError::NoEncoder(format!("AAC: {e}"))
}

impl AacEncoder {
    /// 44.1 or 48 kHz, one or two channels.
    pub fn new(sample_rate: u32, channels: u16) -> Result<Self, CodecError> {
        let count = u8::try_from(channels)
            .ok()
            .filter(|c| matches!(c, 1 | 2))
            .ok_or(CodecError::Unsupported("sound of more than two channels"))?;
        let encoder = StreamEncoder::new(EncoderConfig::new(sample_rate, count, BITRATE)).map_err(failed)?;
        Ok(Self {
            config: encoder.audio_specific_config().map_err(failed)?,
            encoder,
            channels: usize::from(count),
            waiting: Vec::new(),
        })
    }

    /// The `AudioSpecificConfig`.
    pub fn config(&self) -> &[u8] {
        &self.config
    }

    /// Bits per second.
    pub fn bitrate(&self) -> u32 {
        BITRATE
    }

    /// Encodes interleaved samples; returns the packets that are ready.
    pub fn encode(&mut self, pcm: &[i16]) -> Result<Vec<Vec<u8>>, CodecError> {
        self.waiting.extend_from_slice(pcm);
        let length = AAC_FRAME * self.channels;
        let whole = self.waiting.len() / length * length;
        let packets = self.waiting[..whole]
            .chunks_exact(length)
            .map(|samples| self.encoder.encode_access_unit(samples).map_err(failed))
            .collect();
        self.waiting.drain(..whole);
        packets
    }

    /// The last packets.
    pub fn finish(mut self) -> Result<Vec<Vec<u8>>, CodecError> {
        let mut packets = Vec::new();
        if !self.waiting.is_empty() {
            // Completed with silence.
            packets.push(self.encoder.encode_access_unit(&self.waiting).map_err(failed)?);
        }
        packets.push(self.encoder.finish_access_unit().map_err(failed)?);
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_cover_every_sample_and_the_priming() {
        for samples in [0usize, 1, 1024, 1025, 48_000] {
            let mut encoder = AacEncoder::new(48_000, 2).unwrap();
            assert_eq!(encoder.config(), [0x11, 0x90]);
            let mut packets = Vec::new();
            for part in vec![100i16; samples * 2].chunks(1_000) {
                packets.extend(encoder.encode(part).unwrap());
            }
            packets.extend(encoder.finish().unwrap());
            assert_eq!(packets.len(), samples.div_ceil(AAC_FRAME) + 1, "{samples}");
            assert!(packets.iter().all(|p| !p.is_empty()));
        }
        assert!(AacEncoder::new(48_000, 3).is_err());
    }
}
