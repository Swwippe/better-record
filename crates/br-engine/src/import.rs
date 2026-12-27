//! Making a recording out of a video file, so that the editor can work on it.

use std::path::Path;

use br_audio::SAMPLE_RATE;
use br_audio::wav::WavWriter;
use br_core::{MediaTime, PhysicalRect, ScaleFactor};
use br_project::schema::{
    AudioTrack, AudioTracks, CaptureGeometry, CaptureSource, ColorInfo, InputTrack, Project, Segment, VideoCodec,
    VideoTrack,
};
use br_project::{Bundle, BundlePath, SegmentId};

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_AAC, DecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

use crate::EngineError;

/// Creates the recording `bundle` from the MP4 `source`: its pictures, and its
/// sound if it is AAC. Nothing is left behind if it fails.
pub fn import_video(source: &Path, bundle: &Path, app_version: &str) -> Result<(), EngineError> {
    build(source, bundle, app_version).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(bundle);
    })?;
    // Fills in the duration and the clip, as for any recording cut short.
    crate::recovery::recover(bundle)?;
    Ok(())
}

fn build(source: &Path, root: &Path, app_version: &str) -> Result<(), EngineError> {
    let bundle = Bundle::create(root, &Project::new(app_version))?;
    let mut project = bundle.read_project()?;
    let id = SegmentId::from_index(0);
    bundle.create_segment_dir(id)?;
    let path = |name: &str| BundlePath::new(format!("{id}/{name}")).map_err(|e| EngineError::Internal(e.to_string()));
    let video = path("screen.mp4")?;
    let imported = br_mux::import::import(source, &bundle.resolve(&video))?;
    let (width, height) = (imported.size.width, imported.size.height);
    let title = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    project.segments.push(Segment {
        id,
        duration: None,
        source: CaptureSource::Window {
            title,
            executable: None,
        },
        initial_geometry: CaptureGeometry {
            rect: PhysicalRect::new(0, 0, width, height),
            scale: ScaleFactor::IDENTITY,
        },
        screen: VideoTrack {
            path: video,
            codec: VideoCodec::H264,
            width,
            height,
            nominal_fps: imported.fps,
            color: ColorInfo::BT709_LIMITED,
            start_offset: MediaTime::ZERO,
        },
        webcam: None,
        input: InputTrack {
            events: path("input.bin")?,
            cursors: path("cursors/index.json")?,
            geometry: path("geometry.json")?,
        },
        audio: sound_track(source, &bundle, path("system.wav")?, imported.sound_skip),
    });
    bundle.write_project(&project)?;
    Ok(())
}

/// The video's sound, saved as the computer's sound track. A video whose sound
/// cannot be read is still imported, silent.
fn sound_track(source: &Path, bundle: &Bundle, path: BundlePath, skip: u32) -> AudioTracks {
    let written = decode(source, skip).and_then(|samples| {
        let Some(samples) = samples else { return Ok(false) };
        let mut writer = WavWriter::create(&bundle.resolve(&path), CHANNELS)?;
        writer.write(&samples)?;
        writer.sync()?;
        Ok(true)
    });
    match written {
        Ok(true) => AudioTracks {
            system: Some(AudioTrack {
                path,
                sample_rate: SAMPLE_RATE,
                channels: CHANNELS,
            }),
            microphone: None,
        },
        Ok(false) => AudioTracks::default(),
        Err(e) => {
            tracing::warn!("imported without sound: {e}");
            AudioTracks::default()
        }
    }
}

/// The first AAC track as stereo at the project's rate, or `None` if the video
/// has none.
fn decode(source: &Path, skip: u32) -> Result<Option<Vec<f32>>, EngineError> {
    let failed = |e: Error| EngineError::Internal(format!("reading the sound: {e}"));
    let file = std::fs::File::open(source).map_err(|e| EngineError::io(source, e))?;
    let stream = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(failed)?;
    let mut format = probed.format;
    let Some(track) = format.tracks().iter().find(|t| t.codec_params.codec == CODEC_TYPE_AAC) else {
        return Ok(None);
    };
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(failed)?;
    let mut rate = SAMPLE_RATE;
    let mut stereo = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(failed(e)),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(failed)?;
        let spec = *decoded.spec();
        rate = spec.rate;
        let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buffer.copy_interleaved_ref(decoded);
        // The first two channels; one channel is heard on both sides.
        for frame in buffer.samples().chunks_exact(spec.channels.count().max(1)) {
            stereo.push([frame[0], frame.get(1).copied().unwrap_or(frame[0])]);
        }
    }
    let skipped = stereo.get(usize::try_from(skip).unwrap_or(0)..).unwrap_or_default();
    Ok(Some(resample(skipped, rate)))
}

/// To the project's rate, drawing a line between neighbouring samples.
fn resample(frames: &[[f32; 2]], rate: u32) -> Vec<f32> {
    let (from, to) = (u64::from(rate.max(1)), u64::from(SAMPLE_RATE));
    let count = frames.len() as u64 * to / from;
    let mut out = Vec::new();
    for n in 0..count {
        let at = usize::try_from(n * from / to).unwrap_or(usize::MAX);
        let part = (n * from % to) as f32 / to as f32;
        let Some(&a) = frames.get(at) else { break };
        let b = frames.get(at + 1).copied().unwrap_or(a);
        out.extend([a[0] + (b[0] - a[0]) * part, a[1] + (b[1] - a[1]) * part]);
    }
    out
}

const CHANNELS: u16 = 2;

#[cfg(test)]
mod tests {
    use br_mux::{ProgressiveWriter, VideoTrackConfig};
    use br_project::Bundle;
    use br_project::schema::RecordingStatus;

    const SPS: &[u8] = &[0x67, 0x42, 0xC0, 0x1E, 0xDA, 0x02, 0x80, 0xBF, 0xE5, 0x40];
    const PPS: &[u8] = &[0x68, 0xCE, 0x3C, 0x80];

    #[test]
    fn a_video_becomes_a_finished_recording() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("clip.mp4");
        let avcc = br_mux::h264::avc_decoder_configuration_record(SPS, PPS).unwrap();
        let file = std::fs::File::create(&source).unwrap();
        let mut writer = ProgressiveWriter::new(file, VideoTrackConfig::new(avcc, 10), 1_000_000, 20, None).unwrap();
        for i in 0..20u8 {
            let key = i % 10 == 0;
            writer
                .write(&[0, 0, 0, 1, if key { 0x65 } else { 0x41 }, i + 1], key)
                .unwrap();
        }
        writer.finish().unwrap();

        let out = dir.path().join("clip.brec");
        super::import_video(&source, &out, "test").unwrap();
        let (_, project) = Bundle::open(&out).unwrap();
        assert_eq!(project.status, RecordingStatus::Recovered);
        assert_eq!(project.segments[0].duration.unwrap().as_nanos(), 2_000_000_000);
        assert_eq!(project.edit.clips.len(), 1);
    }

    #[cfg(not(windows))]
    #[test]
    fn its_sound_comes_too() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("loud.mp4");
        let mut encoder = br_codec::aac::AacEncoder::new(48_000, 2).unwrap();
        let tone: Vec<i16> = (0..96_000 * 2)
            .map(|i| if (i / 2 / 48) % 2 == 0 { 8_000 } else { -8_000 })
            .collect();
        let track = br_mux::AudioTrackConfig {
            config: encoder.config().to_vec(),
            sample_rate: 48_000,
            channels: 2,
            bitrate: encoder.bitrate(),
            priming: br_codec::aac::AAC_PRIMING,
            samples: 96_000,
        };
        let mut packets = encoder.encode(&tone).unwrap();
        packets.extend(encoder.finish().unwrap());
        let avcc = br_mux::h264::avc_decoder_configuration_record(SPS, PPS).unwrap();
        let file = std::fs::File::create(&source).unwrap();
        let mut writer =
            ProgressiveWriter::new(file, VideoTrackConfig::new(avcc, 10), 1_000_000, 20, Some(track)).unwrap();
        for i in 0..20u8 {
            writer
                .write(&[0, 0, 0, 1, if i == 0 { 0x65 } else { 0x41 }, i + 1], i == 0)
                .unwrap();
        }
        for packet in packets {
            writer.write_audio(&packet).unwrap();
        }
        writer.finish().unwrap();

        let out = dir.path().join("loud.brec");
        super::import_video(&source, &out, "test").unwrap();
        let (bundle, project) = Bundle::open(&out).unwrap();
        let sound = project.segments[0].audio.system.as_ref().unwrap();
        let length = std::fs::metadata(bundle.resolve(&sound.path)).unwrap().len();
        // Two seconds of 16-bit stereo, give or take the encoder's last block.
        assert!((383_000..=400_000).contains(&length), "{length}");
    }
}
