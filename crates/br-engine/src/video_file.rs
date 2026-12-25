//! A recorded video track: encoded packets into an MP4 that is created at the
//! first keyframe.

use std::fs::File;
use std::path::PathBuf;

use br_codec::EncodedPacket;
use br_mux::{Mp4Writer, MuxStats, VideoSample, VideoTrackConfig};

use crate::EngineError;

pub(crate) struct VideoFile {
    path: PathBuf,
    fps: u32,
    mux: Option<Mp4Writer<File>>,
    /// Packets that came before the MP4 could start. Expected zero.
    pub(crate) before_keyframe: u64,
}

/// What happened to a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Written {
    /// It started the file.
    First,
    Next,
    Skipped,
}

impl VideoFile {
    pub(crate) fn new(path: PathBuf, fps: u32) -> Self {
        Self {
            path,
            fps,
            mux: None,
            before_keyframe: 0,
        }
    }

    /// `avcc`: the encoder's, if it has one; else it is read from the packet.
    pub(crate) fn write(
        &mut self,
        packet: &EncodedPacket,
        avcc: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Written, EngineError> {
        let first = self.mux.is_none();
        if first {
            let avcc = avcc().or_else(|| {
                let (sps, pps) = br_mux::h264::parameter_sets(&packet.data)?;
                br_mux::h264::avc_decoder_configuration_record(sps, pps).ok()
            });
            let (true, Some(avcc)) = (packet.keyframe, avcc) else {
                self.before_keyframe += 1;
                return Ok(Written::Skipped);
            };
            self.mux = Some(Mp4Writer::create(&self.path, &VideoTrackConfig::new(avcc, self.fps))?);
        }
        if let Some(mux) = self.mux.as_mut() {
            mux.write(&VideoSample {
                pts: packet.pts,
                dts: packet.dts,
                keyframe: packet.keyframe,
                annex_b: &packet.data,
            })?;
        }
        Ok(if first { Written::First } else { Written::Next })
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.mux.as_ref().map_or(0, |m| m.stats().bytes)
    }

    /// Writes the last fragment and syncs the file, if there is one.
    pub(crate) fn finish(self) -> Result<Option<MuxStats>, EngineError> {
        Ok(self.mux.map(Mp4Writer::finish).transpose()?)
    }
}
