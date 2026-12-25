//! An AAC track of an exported video.

use crate::MuxError;
use crate::boxes::{u16_be, u32_be, write_box, write_full_box};
use crate::writer::write_identity_matrix;

/// Samples (per channel) in an AAC-LC packet.
pub const FRAME: u32 = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrackConfig {
    /// `AudioSpecificConfig` from the encoder.
    pub config: Vec<u8>,
    pub sample_rate: u32,
    pub channels: u16,
    /// Bits per second.
    pub bitrate: u32,
    /// Samples the decoder gives before the first real one: skipped.
    pub priming: u32,
    /// Real samples per channel.
    pub samples: u64,
}

impl AudioTrackConfig {
    pub(crate) fn validate(&self) -> Result<(), MuxError> {
        let ok = !self.config.is_empty()
            && self.config.len() < 64
            && (1..=u32::from(u16::MAX)).contains(&self.sample_rate)
            && self.channels > 0;
        if !ok {
            return Err(MuxError::InvalidTrack("invalid sound settings"));
        }
        self.duration_ms().map(|_| ())
    }

    pub(crate) fn duration_ms(&self) -> Result<u32, MuxError> {
        u32::try_from((self.samples * 1000).div_ceil(u64::from(self.sample_rate)))
            .map_err(|_| MuxError::InvalidTrack("the sound is too long"))
    }
}

/// Writes the `trak` box. `tables` adds what follows `stts`.
pub(crate) fn write_trak(
    out: &mut Vec<u8>,
    track: &AudioTrackConfig,
    packets: usize,
    tables: &dyn Fn(&mut Vec<u8>) -> Result<(), MuxError>,
) -> Result<(), MuxError> {
    let too_long = |_| MuxError::InvalidTrack("the sound is too long");
    let duration = track.duration_ms()?;
    let packets = u32::try_from(packets).map_err(too_long)?;
    let media = u32::try_from(u64::from(packets) * u64::from(FRAME)).map_err(too_long)?;
    write_box(out, b"trak", |o| {
        write_full_box(o, b"tkhd", 0, 0x3, |o| {
            u32_be(o, 0);
            u32_be(o, 0);
            u32_be(o, 2); // track_ID
            u32_be(o, 0);
            u32_be(o, duration);
            o.extend_from_slice(&[0; 8]);
            u16_be(o, 0); // layer
            u16_be(o, 0); // alternate_group
            u16_be(o, 0x0100); // volume
            u16_be(o, 0);
            write_identity_matrix(o);
            u32_be(o, 0);
            u32_be(o, 0);
            Ok(())
        })?;
        write_box(o, b"edts", |o| {
            write_full_box(o, b"elst", 0, 0, |o| {
                u32_be(o, 1);
                u32_be(o, duration);
                u32_be(o, track.priming); // media_time
                u32_be(o, 0x0001_0000); // rate 1.0
                Ok(())
            })
        })?;
        write_box(o, b"mdia", |o| {
            write_full_box(o, b"mdhd", 0, 0, |o| {
                u32_be(o, 0);
                u32_be(o, 0);
                u32_be(o, track.sample_rate);
                u32_be(o, media);
                u16_be(o, 0x55C4); // language "und"
                u16_be(o, 0);
                Ok(())
            })?;
            write_full_box(o, b"hdlr", 0, 0, |o| {
                u32_be(o, 0);
                o.extend_from_slice(b"soun");
                o.extend_from_slice(&[0; 12]);
                o.extend_from_slice(b"Better Record sound\0");
                Ok(())
            })?;
            write_box(o, b"minf", |o| {
                write_full_box(o, b"smhd", 0, 0, |o| {
                    u32_be(o, 0);
                    Ok(())
                })?;
                write_box(o, b"dinf", |o| {
                    write_full_box(o, b"dref", 0, 0, |o| {
                        u32_be(o, 1);
                        write_full_box(o, b"url ", 0, 1, |_| Ok(()))
                    })
                })?;
                write_box(o, b"stbl", |o| {
                    write_full_box(o, b"stsd", 0, 0, |o| {
                        u32_be(o, 1);
                        write_mp4a(o, track)
                    })?;
                    write_full_box(o, b"stts", 0, 0, |o| {
                        u32_be(o, 1);
                        u32_be(o, packets);
                        u32_be(o, FRAME);
                        Ok(())
                    })?;
                    tables(o)
                })
            })
        })
    })
}

fn write_mp4a(o: &mut Vec<u8>, track: &AudioTrackConfig) -> Result<(), MuxError> {
    write_box(o, b"mp4a", |o| {
        o.extend_from_slice(&[0; 6]);
        u16_be(o, 1); // data_reference_index
        o.extend_from_slice(&[0; 8]);
        u16_be(o, track.channels);
        u16_be(o, 16);
        u32_be(o, 0);
        u32_be(o, track.sample_rate << 16);
        write_full_box(o, b"esds", 0, 0, |o| {
            // MPEG-4 descriptors: tag, length, content. All are short.
            let config = track.config.len() as u8;
            o.extend_from_slice(&[0x03, 3 + 2 + 13 + 2 + config + 3, 0, 2, 0]);
            o.extend_from_slice(&[0x04, 13 + 2 + config, 0x40, 0x15, 0, 0x18, 0]);
            u32_be(o, track.bitrate);
            u32_be(o, track.bitrate);
            o.extend_from_slice(&[0x05, config]);
            o.extend_from_slice(&track.config);
            o.extend_from_slice(&[0x06, 1, 2]);
            Ok(())
        })
    })
}
