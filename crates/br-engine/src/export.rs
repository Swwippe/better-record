//! Export: a recording and its edit, drawn frame by frame into an MP4 file.
//!
//! ```text
//! VideoPlayback ─► Recording::picture + Compositor ─► the system's H.264 encoder
//!               (the `encoding` module) ─► ProgressiveWriter ─► <name>.part ─► <name>.mp4
//! Program (cut, mixed sound) ─► AacEncoder ─┘
//! ```
//!
//! The picture is composed by the same code as the preview, at the same times
//! of the recording, so both look the same. On Windows, frames never leave
//! the GPU before they are encoded (except where there is no video processor).

#[cfg_attr(windows, path = "export/d3d11.rs")]
#[cfg_attr(not(windows), path = "export/memory.rs")]
mod encoding;

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use br_audio::mix::Tracks;
use br_audio::program::Program;
use br_audio::{SAMPLE_RATE, wav};
#[cfg(not(windows))]
use br_codec::aac::{AAC_PRIMING, AacEncoder};
#[cfg(windows)]
use br_codec::mf::{AAC_PRIMING, AacEncoder};
use br_codec::{EncodedPacket, EncoderInfo};
use br_core::{MediaTime, PhysicalSize};
use br_gpu::{AdapterRequest, GpuError, wgpu};
use br_mux::{AudioTrackConfig, ProgressiveStats, ProgressiveWriter, VideoTrackConfig};
use br_project::input_log::InputEvent;
use br_project::schema::{Aspect, CaptureGeometry, Edit};
use br_project::tracks::{CursorIndex, GeometryTrack};
use br_project::{SegmentId, Timeline};
use br_render::cursors::CursorSet;
use br_render::mapping::CaptureMapping;
use br_render::recording::Recording;
use br_render::{Compositor, Scene};

use self::encoding::Encoding;
use crate::EngineError;
use crate::playback::{OUTPUT_FORMAT, VideoPlayback};

/// What frames are drawn into.
const FRAME_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;
/// A multiple of every frame rate offered.
const TIMESCALE: u32 = 60_000;
/// The widest and tallest picture that the H.264 encoders take.
const MAX_SIDE: u32 = if cfg!(target_os = "linux") { 3840 } else { 4096 };

/// What a recording is made of.
#[derive(Debug, Clone)]
pub struct ExportSource {
    /// The bundle, for the cursors recorded in it.
    pub root: PathBuf,
    pub video: PathBuf,
    pub webcam: Option<PathBuf>,
    pub segment: SegmentId,
    pub duration: MediaTime,
    pub initial_geometry: CaptureGeometry,
    pub geometry: GeometryTrack,
    pub events: Arc<[InputEvent]>,
    pub cursors: CursorIndex,
    /// The recorded sounds, if any.
    pub sounds: Tracks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportSettings {
    /// Even, at most 4096 on each side.
    pub size: PhysicalSize,
    /// Must divide 60 000.
    pub fps: u32,
}

/// The picture size for a short side of `lines` (1080, 2160).
pub fn output_size(aspect: Aspect, video: PhysicalSize, lines: u32) -> PhysicalSize {
    let (w, h) = aspect.ratio().unwrap_or((video.width.max(1), video.height.max(1)));
    let (long, short) = (f64::from(w.max(h)), f64::from(w.min(h)));
    let mut short_side = f64::from(lines);
    let mut long_side = short_side * long / short;
    let too_long = long_side / f64::from(MAX_SIDE);
    if too_long > 1.0 {
        (long_side, short_side) = (long_side / too_long, short_side / too_long);
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 16..=4096"
    )]
    let even = |v: f64| ((v / 2.0).round() * 2.0).clamp(16.0, f64::from(MAX_SIDE)) as u32;
    let (long_side, short_side) = (even(long_side), even(short_side));
    if w >= h {
        PhysicalSize::new(long_side, short_side)
    } else {
        PhysicalSize::new(short_side, long_side)
    }
}

/// Follows and cancels an export from another thread.
#[derive(Debug, Default)]
pub struct ExportControl {
    cancelled: AtomicBool,
    paused: AtomicBool,
    frames: AtomicU32,
    total: AtomicU32,
}

impl ExportControl {
    /// The export ends shortly after, leaving no file.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Nothing is drawn or encoded while `paused`.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    fn wait_while_paused(&self) {
        while self.is_paused() && !self.is_cancelled() {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// Frames drawn, and how many there will be (0: not known yet).
    pub fn progress(&self) -> (u32, u32) {
        (self.frames.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
    }
}

#[derive(Debug, Clone)]
pub struct ExportSummary {
    pub size: PhysicalSize,
    pub mux: ProgressiveStats,
    pub encoder: EncoderInfo,
}

/// The unfinished file: removed unless it is kept.
struct PartFile {
    path: PathBuf,
    kept: bool,
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.kept
            && let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("cannot remove {}: {e}", self.path.display());
        }
    }
}

/// Exports to `destination`, which is replaced only once the export is
/// complete. `None` when cancelled. Runs on the calling thread.
pub fn export(
    source: &ExportSource,
    edit: &Edit,
    settings: ExportSettings,
    destination: &Path,
    control: &ExportControl,
) -> Result<Option<ExportSummary>, EngineError> {
    let ExportSettings { size, fps } = settings;
    if fps == 0 || !TIMESCALE.is_multiple_of(fps) || size.width % 2 != 0 || size.height % 2 != 0 || size.is_empty() {
        return Err(EngineError::Internal(format!("invalid export settings: {settings:?}")));
    }
    let mut playback = VideoPlayback::open(&source.video, AdapterRequest::Any)?;
    let gpu = playback
        .gpu()
        .cloned()
        .ok_or_else(|| EngineError::Internal("the playback has no GPU device".into()))?;
    let video_size = playback
        .size()
        .ok_or_else(|| EngineError::Internal("the video has no size".into()))?;
    let timeline = Timeline::new(&edit.clips, source.segment, source.duration);
    let total = frame_count(timeline.duration(), fps);
    control.total.store(total, Ordering::Relaxed);

    let mut webcam = source
        .webcam
        .as_ref()
        .map(|path| VideoPlayback::open(path, AdapterRequest::Any))
        .transpose()?;
    let mut recording = Recording::new(
        source.segment,
        &source.events,
        CaptureMapping::new(source.initial_geometry, &source.geometry, video_size),
        CursorSet::load(&source.cursors, &source.root),
    )
    .with_webcam(webcam.as_ref().and_then(VideoPlayback::size));
    let mut compositor = Compositor::new(gpu.device(), FRAME_FORMAT.add_srgb_suffix())?;
    compositor.set_assets(source.root.clone());
    let target = gpu.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("br-engine: export frame"),
        size: wgpu::Extent3d {
            width: size.width,
            height: size.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FRAME_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[FRAME_FORMAT.add_srgb_suffix()],
        texture_binding_view_dimension: None,
    });
    let target_view = target.create_view(&wgpu::TextureViewDescriptor {
        format: Some(FRAME_FORMAT.add_srgb_suffix()),
        ..Default::default()
    });

    let mut encoding = Encoding::new(&gpu, size, fps)?;
    let info = encoding.info().clone();

    let mut part = PartFile {
        path: part_path(destination),
        kept: false,
    };
    let mut sound = if source.sounds.is_empty() {
        None
    } else {
        Some(Sound::new(&source.sounds, edit, &timeline)?)
    };
    let mut output = Output {
        audio: sound.as_ref().map(|s| s.track.clone()),
        path: &part.path,
        fps,
        total,
        writer: None,
    };
    for n in 0..total {
        control.wait_while_paused();
        if control.is_cancelled() {
            return Ok(None);
        }
        let time = frame_time(n, fps);
        let source_time = timeline.to_source(time);
        let video = playback
            .frame_at(source_time)?
            .create_view(&wgpu::TextureViewDescriptor {
                format: Some(OUTPUT_FORMAT.add_srgb_suffix()),
                ..Default::default()
            });
        if !playback.gpu().is_some_and(|g| Arc::ptr_eq(g, &gpu)) {
            // Everything else here lives on the lost device.
            return Err(GpuError::DeviceLost("the graphics card was reset during the export".into()).into());
        }
        let mut picture = recording.picture(source_time, size, edit);
        if let (Some(draw), Some(playback)) = (&mut picture.extras.webcam, &mut webcam) {
            draw.view = playback.linear_view_at(source_time, &gpu)?;
        }
        compositor.render(
            &gpu,
            &target_view,
            &Scene {
                layout: picture.layout,
                shutter: picture.shutter,
                background: &edit.canvas.background,
                video: &video,
                cursor: picture.cursor,
                clicks: &picture.clicks,
                extras: picture.extras,
            },
        )?;
        if !encoding.send(&target, time, &|| control.is_cancelled())? {
            return Ok(None);
        }
        for packet in encoding.packets() {
            output.write(&packet, encoding.avcc())?;
        }
        // Twice a second, once the file is there.
        if n % (fps / 2).max(1) == 0
            && let (Some(sound), Some(writer)) = (&mut sound, &mut output.writer)
        {
            sound.write(frame_time(n + fps / 2, fps), writer)?;
        }
        control.frames.store(n + 1, Ordering::Relaxed);
    }
    let avcc = encoding.avcc();
    let Some(rest) = encoding.finish(&|| control.is_cancelled())? else {
        return Ok(None);
    };
    for packet in rest {
        output.write(&packet, avcc.clone())?;
    }
    let mut writer = output
        .writer
        .ok_or_else(|| EngineError::Internal("the encoder produced nothing".into()))?;
    if let Some(sound) = sound {
        sound.finish(&mut writer)?;
    }
    if writer.size() != size {
        return Err(EngineError::Internal(format!(
            "the encoder made {:?} instead of {size:?}",
            writer.size()
        )));
    }
    let (file, mux) = writer.finish()?;
    if mux.frames != total {
        return Err(EngineError::Internal(format!(
            "{} of {total} frames were encoded",
            mux.frames
        )));
    }
    let file = file
        .into_inner()
        .map_err(|e| EngineError::io(&part.path, e.into_error()))?;
    file.sync_all().map_err(|e| EngineError::io(&part.path, e))?;
    drop(file);
    // The last moment to change one's mind.
    if control.is_cancelled() {
        return Ok(None);
    }
    std::fs::rename(&part.path, destination).map_err(|e| EngineError::io(destination, e))?;
    part.kept = true;
    Ok(Some(ExportSummary {
        size,
        mux,
        encoder: info,
    }))
}

/// Frames that cover `duration`, at least one.
fn frame_count(duration: MediaTime, fps: u32) -> u32 {
    let frames = (i128::from(duration.as_nanos().max(0)) * i128::from(fps) + 999_999_999) / 1_000_000_000;
    u32::try_from(frames).unwrap_or(u32::MAX).max(1)
}

fn frame_time(n: u32, fps: u32) -> MediaTime {
    MediaTime::from_nanos(i64::from(n) * 1_000_000_000 / i64::from(fps))
}

/// Next to `destination`, so that it can be moved there.
fn part_path(destination: &Path) -> PathBuf {
    let mut name = destination.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.part", std::process::id()));
    destination.with_file_name(name)
}

/// The edited sound, encoded.
struct Sound {
    program: Program,
    encoder: AacEncoder,
    track: AudioTrackConfig,
    samples: Vec<f32>,
}

type Writer = ProgressiveWriter<BufWriter<File>>;

impl Sound {
    fn new(tracks: &Tracks, edit: &Edit, timeline: &Timeline) -> Result<Self, EngineError> {
        const CHANNELS: u16 = 2;
        let program = Program::open(tracks, edit.audio, timeline)?;
        let encoder = AacEncoder::new(SAMPLE_RATE, CHANNELS)?;
        let track = AudioTrackConfig {
            config: encoder.config().to_vec(),
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS,
            bitrate: encoder.bitrate(),
            priming: AAC_PRIMING,
            samples: program.frames().max(0).unsigned_abs(),
        };
        Ok(Self {
            program,
            encoder,
            track,
            samples: Vec::new(),
        })
    }

    /// Writes the sound up to `time` of the edited video.
    fn write(&mut self, time: MediaTime, writer: &mut Writer) -> Result<(), EngineError> {
        let end = br_audio::frame_of(time).min(self.program.frames());
        // Half a second at a time.
        while self.program.position() < end {
            let frames = usize::try_from(end - self.program.position()).unwrap_or(0).min(24_000);
            self.samples.resize(frames * 2, 0.0);
            self.program.read(&mut self.samples)?;
            let pcm: Vec<i16> = self.samples.iter().map(|s| wav::to_i16(*s)).collect();
            for packet in self.encoder.encode(&pcm)? {
                writer.write_audio(&packet)?;
            }
        }
        Ok(())
    }

    fn finish(mut self, writer: &mut Writer) -> Result<(), EngineError> {
        self.write(MediaTime::from_nanos(i64::MAX), writer)?;
        for packet in self.encoder.finish()? {
            writer.write_audio(&packet)?;
        }
        Ok(())
    }
}

/// The file, created at the first packet, whose parameter sets it needs.
struct Output<'a> {
    audio: Option<AudioTrackConfig>,
    path: &'a Path,
    fps: u32,
    total: u32,
    writer: Option<Writer>,
}

impl Output<'_> {
    fn write(&mut self, packet: &EncodedPacket, avcc: Option<Vec<u8>>) -> Result<(), EngineError> {
        let writer = match &mut self.writer {
            Some(w) => w,
            None => {
                let avcc = avcc
                    .or_else(|| {
                        let (sps, pps) = br_mux::h264::parameter_sets(&packet.data)?;
                        br_mux::h264::avc_decoder_configuration_record(sps, pps).ok()
                    })
                    .ok_or_else(|| EngineError::Internal("a video without parameter sets".into()))?;
                let track = VideoTrackConfig {
                    timescale: TIMESCALE,
                    ..VideoTrackConfig::new(avcc, self.fps)
                };
                let file = File::create(self.path).map_err(|e| EngineError::io(self.path, e))?;
                self.writer.insert(ProgressiveWriter::new(
                    BufWriter::with_capacity(1 << 20, file),
                    track,
                    TIMESCALE / self.fps,
                    self.total,
                    self.audio.clone(),
                )?)
            }
        };
        Ok(writer.write(&packet.data, packet.keyframe)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_even_and_within_what_encoders_take() {
        let video = PhysicalSize::new(1921, 1201);
        let size = |aspect, lines| {
            let s = output_size(aspect, video, lines);
            (s.width, s.height)
        };
        assert_eq!(size(Aspect::Landscape, 1080), (1920, 1080));
        assert_eq!(size(Aspect::Landscape, 2160), (3840, 2160));
        assert_eq!(size(Aspect::Portrait, 1080), (1080, 1920));
        assert_eq!(size(Aspect::Square, 2160), (2160, 2160));
        assert_eq!(size(Aspect::Source, 1080), (1728, 1080));
        let wide = output_size(Aspect::Source, PhysicalSize::new(3440, 1440), 2160);
        let expected = if MAX_SIDE == 4096 { (4096, 1714) } else { (3840, 1608) };
        assert_eq!((wide.width, wide.height), expected);
    }

    #[test]
    fn frames_cover_the_duration() {
        assert_eq!(frame_count(MediaTime::ZERO, 60), 1);
        assert_eq!(frame_count(MediaTime::from_nanos(1_000_000_000), 60), 60);
        assert_eq!(frame_count(MediaTime::from_nanos(1_000_000_001), 60), 61);
        assert_eq!(frame_time(60, 60), MediaTime::from_nanos(1_000_000_000));
    }
}
