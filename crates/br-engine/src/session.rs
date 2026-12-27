//! A recording: capture, encoding, muxing and input recording of
//! one segment into a `.brec` bundle.
//!
//! Start: the bundle is created and locked, then the capture session, the
//! encoder and the sound devices are prepared (slow, before any clock starts). Only then is the
//! origin (start gate) taken; input hooks and capture begin right after it,
//! so input and video share one timeline with nothing of the set-up in it.
//!
//! Stop, in this order, every step bounded:
//! 1. input hooks off, `input.bin` and its side files synced; sound files
//!    ended at that moment and synced;
//! 2. capture stopped (no new frames);
//! 3. encoder drained (bounded wait), remaining packets muxed;
//! 4. last fragment written and the MP4 synced;
//! 5. `project.json` rewritten as `complete`, lock released.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::thread::JoinHandle;
use std::time::Duration;

use br_audio::SAMPLE_RATE;
use br_audio::recorder::{Input, TrackRecorder};
use br_capture::{CaptureStats, CaptureTarget, EndReason};
use br_codec::{EncodedPacket, EncoderInfo, EncoderPreference, EncoderStats};
use br_core::{MediaTime, MonoTime, MonotonicClock};
use br_input::{GeometrySource, InputOptions, InputPaths, InputStats};
use br_mux::MuxStats;
use br_platform::SystemClock;
use br_platform::ink::{Ink, InkStyle};
use br_project::drawing;
use br_project::schema::{
    AudioTrack, AudioTracks, CaptureGeometry, CaptureSource, Clip, ColorInfo, InputTrack, RecordingStatus, Segment,
    VideoCodec, VideoTrack,
};
use br_project::{Bundle, BundlePath, ItemId, Project, SegmentId};
use serde::Serialize;

use crate::EngineError;
use crate::backend::{self, Capture, Encoder, Frame, InputRecorder, Prepared};
pub use crate::backend::{Adapter, CaptureInfo};
use crate::follow::Follower;
use crate::lock::BundleLock;
use crate::video_file::{VideoFile, Written};
use crate::webcam::WebcamRecorder;

/// How often the frame loop checks for a stop request when no frame comes.
const POLL: Duration = Duration::from_millis(50);
/// Input events reach the disk at least this often.
const INPUT_FLUSH: Duration = Duration::from_millis(250);
/// How far the clip being recorded goes in the project file until its end is
/// known (a week): a recovery shortens it to the files.
const UNKNOWN_END: MediaTime = MediaTime::from_nanos(7 * 24 * 3600 * 1_000_000_000);

#[derive(Debug, Clone)]
pub struct RecordingConfig {
    /// Background replay: no full video is written, and clips go to this folder.
    pub clips_only: Option<std::path::PathBuf>,
    /// Also saves this much of the end as `replay.mp4`: 2, 4, 5 or 10; 0 for none.
    pub replay_minutes: u8,
    /// The `.brec` directory to create. It must not exist.
    pub bundle: PathBuf,
    pub target: CaptureTarget,
    /// Goes to the display where the pointer is. For a display, when there
    /// are several.
    pub follow_pointer: bool,
    /// The mouse draws while Ctrl and Alt are held (`br_project::drawing`).
    pub drawing: bool,
    /// Frame rate to guarantee while content moves (see `br_capture::frame_interval`).
    pub fps: u32,
    pub encoder: EncoderPreference,
    /// The graphics card to capture on. By default, the one that drives the
    /// display: its pictures are already there.
    pub adapter: Option<Adapter>,
    pub sound: SoundConfig,
    /// From `crate::webcam::webcams`.
    pub webcam: Option<String>,
    /// The shortcut that stops the recording: not part of it.
    pub own_shortcut: Option<br_input::Chord>,
    pub app_version: String,
}

/// Which sounds to record, each on its own track.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SoundConfig {
    /// What the computer plays. Skipped when it has no sound output.
    pub system: bool,
    pub microphone: Option<MicrophoneChoice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicrophoneChoice {
    Default,
    /// From `br_audio::microphones`.
    Id(String),
}

/// Live counters, readable while recording.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub frames: u64,
    pub packets: u64,
    pub bytes: u64,
    /// Time of the first video frame on the segment timeline, once known.
    pub first_frame: Option<MediaTime>,
    /// The capture source went away; the session should be stopped.
    pub source_lost: bool,
    /// The microphone is unplugged: silence is recorded until it is back.
    pub microphone_lost: bool,
    /// The webcam stopped: the rest is recorded without it.
    pub webcam_lost: bool,
    /// The pipeline stopped on an error (returned by `stop`); the session
    /// should be stopped.
    pub failed: bool,
}

#[derive(Default)]
struct SharedProgress {
    frames: AtomicU64,
    packets: AtomicU64,
    bytes: AtomicU64,
    first_frame_ns: AtomicI64,
    has_first_frame: AtomicBool,
    source_lost: AtomicBool,
    failed: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub bundle: PathBuf,
    pub segment: SegmentId,
    pub capture: CaptureInfo,
    pub encoder: EncoderInfo,
    pub frame_interval_ms: f64,
}

/// Everything that happened, for `br record` and for diagnostics.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub info: SessionInfo,
    pub duration: MediaTime,
    /// First video frame relative to the origin of `input.bin`. Video sample
    /// times are absolute on the same timeline, so nothing is ever shifted.
    pub video_start_offset: MediaTime,
    pub end_reason: Option<EndReason>,
    pub capture: CaptureStats,
    pub encoder: EncoderStats,
    pub mux: MuxStats,
    pub input: InputStats,
    /// Frames that reached the encoder before the MP4 could start (no
    /// keyframe yet). Expected zero.
    pub packets_before_keyframe: u64,
}

pub struct RecordingSession {
    bundle: Bundle,
    project: Project,
    lock: Option<BundleLock>,
    info: SessionInfo,
    origin: MonoTime,
    input: Option<InputRecorder>,
    sounds: Sounds,
    webcam: Option<WebcamRecorder>,
    pump: Option<JoinHandle<Result<PumpOutcome, EngineError>>>,
    stop: Arc<AtomicBool>,
    pause: Arc<SharedPause>,
    /// What was recorded before each pause, and since when it is recording
    /// (`None`: paused).
    kept: Vec<(MediaTime, MediaTime)>,
    running_since: Option<MediaTime>,
    progress: Arc<SharedProgress>,
}

impl std::fmt::Debug for RecordingSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingSession")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

struct PumpOutcome {
    capture: CaptureStats,
    encoder: EncoderStats,
    mux: Option<MuxStats>,
    end_reason: Option<EndReason>,
    packets_before_keyframe: u64,
}

#[derive(Default)]
struct Sounds {
    system: Option<TrackRecorder>,
    microphone: Option<TrackRecorder>,
}

impl Sounds {
    /// Opens the devices and creates the files.
    fn prepare(
        config: &SoundConfig,
        bundle: &Bundle,
        files: &SegmentFiles,
    ) -> Result<(Self, AudioTracks), EngineError> {
        let track = |input: Input, path: &BundlePath| {
            let track = AudioTrack {
                path: path.clone(),
                sample_rate: SAMPLE_RATE,
                channels: input.channels(),
            };
            TrackRecorder::prepare(input, &bundle.resolve(path)).map(|r| (r, track))
        };
        let system = config.system && {
            let output = br_audio::has_output();
            if !output {
                tracing::warn!("no sound output: the computer's sound is not recorded");
            }
            output
        };
        let system = system.then(|| track(Input::System, &files.system)).transpose()?;
        let microphone = config
            .microphone
            .as_ref()
            .map(|choice| {
                let id = match choice {
                    MicrophoneChoice::Default => None,
                    MicrophoneChoice::Id(id) => Some(id.clone()),
                };
                track(Input::Microphone(id), &files.microphone)
            })
            .transpose()?;
        let (system, system_track) = system.unzip();
        let (microphone, microphone_track) = microphone.unzip();
        Ok((
            Self { system, microphone },
            AudioTracks {
                system: system_track,
                microphone: microphone_track,
            },
        ))
    }

    fn set_paused(&self, paused: bool) {
        for r in self.system.iter().chain(&self.microphone) {
            r.set_paused(paused);
        }
    }

    fn begin(&self, origin: MonoTime) {
        for r in self.system.iter().chain(&self.microphone) {
            r.begin(origin);
        }
    }

    /// Ends both files, and gives the first error.
    fn stop(&mut self, end: MonoTime) -> Result<(), EngineError> {
        let mut outcome = Ok(());
        for r in self.system.take().into_iter().chain(self.microphone.take()) {
            outcome = outcome.and(r.stop(end).map_err(EngineError::from));
        }
        outcome
    }
}

impl RecordingSession {
    /// Creates the bundle and starts recording into it. If anything fails
    /// before the recording runs, the bundle (created by this call, so holding
    /// nothing else) is removed again.
    pub fn start(config: &RecordingConfig) -> Result<Self, EngineError> {
        let root = std::path::absolute(&config.bundle).map_err(|e| EngineError::io(&config.bundle, e))?;
        let bundle = Bundle::create(&root, &Project::new(&config.app_version))?;
        // Fails only if another process opened the new bundle in between: leave it to that process.
        let (lock, _) = BundleLock::acquire(bundle.root())?;
        // On failure, everything `begin` opened is closed before the removal.
        Self::begin(bundle, lock, config).inspect_err(|e| {
            tracing::warn!("recording did not start ({e}); removing {}", root.display());
            if let Err(e) = std::fs::remove_dir_all(&root) {
                tracing::warn!("could not remove {}: {e}", root.display());
            }
        })
    }

    fn begin(bundle: Bundle, lock: BundleLock, config: &RecordingConfig) -> Result<Self, EngineError> {
        let mut project = bundle.read_project()?;
        let segment_id = SegmentId::from_index(0);
        bundle.create_segment_dir(segment_id)?;

        let (source, display) = describe_target(&config.target)?;
        let Prepared {
            capture,
            mut encoder,
            interval,
            fps,
            open,
        } = backend::prepare(config, display.as_ref())?;
        let capture_info = capture.info().clone();
        let encoder_info = encoder.info().clone();

        let mut seg = segment_paths(segment_id)?;
        if config.clips_only.is_some() {
            // Replay can stay on for hours: its sound files must not grow.
            let ring = |name: &str| {
                BundlePath::new(format!("{segment_id}/{name}.ring.wav"))
                    .map_err(|e| EngineError::Internal(e.to_string()))
            };
            seg.system = ring("system")?;
            seg.microphone = ring("microphone")?;
        }
        let (sounds, audio) = Sounds::prepare(&config.sound, &bundle, &seg)?;
        let (webcam, webcam_track) = config
            .webcam
            .as_ref()
            .map(|id| WebcamRecorder::prepare(id, bundle.resolve(&seg.webcam)))
            .transpose()?
            .unzip();
        let follow = match (&config.target, &display) {
            (CaptureTarget::Display(_), Some(current)) if config.follow_pointer => {
                let displays = br_platform::list_displays()?;
                let stage = br_input::Stage::default();
                (displays.len() > 1).then(|| (stage.clone(), Follower::new(stage, open, displays, current)))
            }
            _ => None,
        };
        let (stage, follow) = follow.unzip();
        let geometry_source = match &config.target {
            CaptureTarget::Display(_) if stage.is_some() => GeometrySource::Stage(stage.unwrap_or_default()),
            CaptureTarget::Display(id) => GeometrySource::Display(id.clone()),
            CaptureTarget::Window(id) => GeometrySource::Window(*id),
            #[cfg(target_os = "linux")]
            CaptureTarget::Picked(_) => {
                br_input::warm_up();
                let pointer = capture.pointer().map(GeometrySource::Feed);
                pointer.ok_or_else(|| EngineError::Internal("the capture has no pointer".into()))?
            }
        };
        let (rect, scale) = match &config.target {
            CaptureTarget::Display(id) => br_platform::display_geometry(id),
            CaptureTarget::Window(id) => br_platform::window_geometry(*id),
            // Places are given inside the picture.
            #[cfg(target_os = "linux")]
            CaptureTarget::Picked(_) => {
                let size = capture_info.initial_size;
                Some((
                    br_core::PhysicalRect::new(0, 0, size.width, size.height),
                    br_core::ScaleFactor::IDENTITY,
                ))
            }
        }
        .ok_or_else(|| EngineError::Internal("the capture target has no geometry".into()))?;
        project.segments.push(Segment {
            id: segment_id,
            duration: None,
            source,
            initial_geometry: CaptureGeometry { rect, scale },
            screen: VideoTrack {
                path: seg.video.clone(),
                codec: VideoCodec::H264,
                width: encoder_info.encoded_size.width,
                height: encoder_info.encoded_size.height,
                nominal_fps: fps,
                color: ColorInfo::BT709_LIMITED,
                // Provisional: set from the first frame (and by recovery from the MP4).
                start_offset: MediaTime::ZERO,
            },
            webcam: webcam_track.map(|t| VideoTrack {
                path: seg.webcam.clone(),
                codec: VideoCodec::H264,
                width: t.size.width,
                height: t.size.height,
                nominal_fps: t.fps,
                color: ColorInfo::BT709_LIMITED,
                start_offset: MediaTime::ZERO,
            }),
            input: InputTrack {
                events: seg.events.clone(),
                cursors: seg.cursors.clone(),
                geometry: seg.geometry.clone(),
            },
            audio,
        });
        project.edit.drawings.show = config.drawing;
        let color = project.edit.drawings.color;
        let ink = config.drawing.then(|| {
            Ink::start(InkStyle {
                color: [color.r, color.g, color.b],
                width: drawing::WIDTH,
                stays: Duration::from_nanos(drawing::STAYS.unsigned_abs()),
                goes: Duration::from_nanos(drawing::GOES.unsigned_abs()),
            })
        });
        let ink = ink.flatten();
        bundle.write_project(&project)?;

        // Start gate: one origin for input and video, taken when everything is ready.
        let origin = SystemClock.now();
        encoder.set_origin(origin)?;
        let input = InputRecorder::start(InputOptions {
            origin,
            paths: InputPaths::for_segment(bundle.root(), &segment_id.to_string()),
            geometry: Some(geometry_source),
            flush_interval: INPUT_FLUSH,
            synthetic_shortcuts: false,
            ink,
            own_shortcut: config.own_shortcut,
        })?;
        capture.begin()?;
        sounds.begin(origin);
        if let Some(webcam) = &webcam {
            webcam.begin(origin);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(SharedPause::default());
        let progress = Arc::new(SharedProgress::default());
        let pump = Pump {
            capture,
            closed: CaptureStats::default(),
            follow,
            last: None,
            encoder,
            file: VideoFile::new(bundle.resolve(&seg.video), fps),
            replay: crate::rolling::start(
                config.replay_minutes,
                bundle.root(),
                fps,
                br_audio::mix::Tracks {
                    system: Some(bundle.resolve(&seg.system)),
                    microphone: Some(bundle.resolve(&seg.microphone)),
                },
                project.edit.audio,
                config.clips_only.clone(),
            ),
            clips_only: config.clips_only.is_some(),
            replay_out: bundle.root().join("replay.mp4"),
            stop: Arc::clone(&stop),
            pause: Arc::clone(&pause),
            progress: Arc::clone(&progress),
        };
        let pump = std::thread::Builder::new()
            .name("recording-pump".into())
            .spawn(move || {
                let progress = Arc::clone(&pump.progress);
                pump.run().inspect_err(|e| {
                    tracing::error!("recording pipeline failed: {e}");
                    progress.failed.store(true, Ordering::Relaxed);
                })
            })
            .map_err(|e| EngineError::Internal(e.to_string()))?;

        let info = SessionInfo {
            bundle: bundle.root().to_path_buf(),
            segment: segment_id,
            capture: capture_info,
            encoder: encoder_info,
            frame_interval_ms: interval.as_secs_f64() * 1e3,
        };
        Ok(Self {
            bundle,
            project,
            lock: Some(lock),
            info,
            origin,
            input: Some(input),
            sounds,
            webcam,
            pump: Some(pump),
            stop,
            pause,
            kept: Vec::new(),
            running_since: Some(MediaTime::ZERO),
            progress,
        })
    }

    pub fn info(&self) -> &SessionInfo {
        &self.info
    }

    pub fn progress(&self) -> Progress {
        let p = &self.progress;
        Progress {
            frames: p.frames.load(Ordering::Relaxed),
            packets: p.packets.load(Ordering::Relaxed),
            bytes: p.bytes.load(Ordering::Relaxed),
            first_frame: p
                .has_first_frame
                .load(Ordering::Acquire)
                .then(|| MediaTime::from_nanos(p.first_frame_ns.load(Ordering::Relaxed))),
            source_lost: p.source_lost.load(Ordering::Relaxed),
            microphone_lost: self.sounds.microphone.as_ref().is_some_and(TrackRecorder::is_lost),
            webcam_lost: self.webcam.as_ref().is_some_and(WebcamRecorder::is_lost),
            failed: p.failed.load(Ordering::Relaxed),
        }
    }

    /// What was recorded so far, without the pauses.
    pub fn elapsed(&self) -> MediaTime {
        let kept: i64 = self.kept.iter().map(|(from, to)| to.as_nanos() - from.as_nanos()).sum();
        let running = self.running_since.map_or(0, |from| {
            SystemClock.now().media_time_since(self.origin).as_nanos() - from.as_nanos()
        });
        MediaTime::from_nanos(kept + running)
    }

    pub fn is_paused(&self) -> bool {
        self.running_since.is_none()
    }

    /// Pauses or goes on. Nothing of the screen, the webcam, the sounds, the
    /// clicks and the keys is kept meanwhile. The files keep the computer's
    /// time, so that everything stays aligned; the clips leave the pauses out.
    pub fn set_paused(&mut self, paused: bool) -> Result<(), EngineError> {
        if paused == self.is_paused() {
            return Ok(());
        }
        let now = SystemClock.now();
        let time = now.media_time_since(self.origin);
        if !paused {
            self.pause.resumed_at.store(now.as_nanos(), Ordering::Relaxed);
        }
        self.pause.paused.store(paused, Ordering::Release);
        self.sounds.set_paused(paused);
        if let Some(input) = &self.input {
            input.set_paused(paused);
        }
        if let Some(webcam) = &self.webcam {
            webcam.set_paused(paused);
        }
        if let Some(from) = self.running_since.take() {
            self.kept.push((from, time));
        } else {
            self.running_since = Some(time);
        }
        // For a recovery: the last clip ends where the files do.
        self.project.edit.clips = self.clips(MediaTime::from_nanos(time.as_nanos() + UNKNOWN_END.as_nanos()));
        self.bundle.write_project(&self.project)?;
        Ok(())
    }

    /// What was recorded, up to `end`, without the pauses.
    fn clips(&self, end: MediaTime) -> Vec<Clip> {
        let Some(segment) = self.project.segments.first().map(|s| s.id) else {
            return Vec::new();
        };
        self.kept
            .iter()
            .copied()
            .chain(self.running_since.map(|from| (from, end)))
            .filter(|(from, to)| to > from)
            .map(|(src_in, src_out)| Clip {
                id: ItemId::new(),
                segment,
                src_in,
                src_out,
                speed: 1.0,
            })
            .collect()
    }

    /// Stops in the documented order and finalizes the bundle. Every step
    /// runs even if an earlier one failed: on any error the bundle is still
    /// finalized (as `recovered`, from what reached the disk) and the first
    /// error is returned.
    pub fn stop(mut self) -> Result<SessionSummary, EngineError> {
        let end = SystemClock.now();
        let stop_time = end.media_time_since(self.origin);

        // 1. Input first: no more events, input.bin synced.
        let input = self
            .input
            .take()
            .map(InputRecorder::stop)
            .transpose()
            .map_err(EngineError::from);
        let sound = self.sounds.stop(end);
        // What it filmed is kept, and the recording is whole without it.
        if let Some(Err(e)) = self.webcam.take().map(WebcamRecorder::stop) {
            tracing::warn!("the webcam track ends early: {e}");
        }
        // 2–4. Capture, encoder drain, MP4 sync, in the pump thread.
        self.stop.store(true, Ordering::Release);
        let outcome = self
            .pump
            .take()
            .ok_or_else(|| EngineError::Internal("already stopped".into()))
            .and_then(|pump| {
                pump.join()
                    .map_err(|_| EngineError::Internal("the recording thread panicked".into()))?
            });

        // 5. Finalize the project from what is on disk.
        let repaired = crate::recovery::repair_segments(&self.bundle, &mut self.project)?;
        let segment = repaired.first().cloned();
        let video_start_offset = segment.as_ref().map_or(MediaTime::ZERO, |s| s.start_offset);
        let duration = segment.as_ref().map_or(stop_time, |s| s.duration.max(stop_time));
        if let Some(s) = self.project.segments.first_mut() {
            s.duration = Some(duration);
        }
        self.project.edit.clips = self.clips(duration);
        self.project.status = if input.is_err() || sound.is_err() || outcome.is_err() {
            RecordingStatus::Recovered
        } else {
            RecordingStatus::Complete
        };
        self.bundle.write_project(&self.project)?;
        if let Some(lock) = self.lock.take() {
            lock.release();
        }

        let input = input?;
        sound?;
        let outcome = outcome?;
        Ok(SessionSummary {
            info: self.info.clone(),
            duration,
            video_start_offset,
            end_reason: outcome.end_reason,
            capture: outcome.capture,
            encoder: outcome.encoder,
            mux: outcome.mux.unwrap_or_default(),
            input: input.unwrap_or_default(),
            packets_before_keyframe: outcome.packets_before_keyframe,
        })
    }
}

impl Drop for RecordingSession {
    fn drop(&mut self) {
        // Not stopped explicitly: stop the threads; the bundle stays
        // `recording` and is repaired by the next recovery.
        self.stop.store(true, Ordering::Release);
        if let Some(input) = self.input.take() {
            let _ = input.stop();
        }
        if let Some(pump) = self.pump.take() {
            let _ = pump.join();
        }
    }
}

/// Told to the frame loop.
#[derive(Debug, Default)]
struct SharedPause {
    paused: AtomicBool,
    /// The last time it went on ([`MonoTime`]).
    resumed_at: AtomicU64,
}

/// The frame loop: capture → encoder → muxer, on its own thread.
struct Pump {
    capture: Capture,
    /// Of the displays recorded before this one.
    closed: CaptureStats,
    follow: Option<Follower>,
    /// The time of the last frame encoded.
    last: Option<MonoTime>,
    encoder: Encoder,
    file: VideoFile,
    replay: Option<crate::rolling::RollingVideo>,
    replay_out: std::path::PathBuf,
    clips_only: bool,
    stop: Arc<AtomicBool>,
    pause: Arc<SharedPause>,
    progress: Arc<SharedProgress>,
}

impl Pump {
    fn run(mut self) -> Result<PumpOutcome, EngineError> {
        let mut end_reason = None;
        // The latest frame of a pause. Frames come only when something
        // changes: it is what is shown when the recording goes on.
        let mut held: Option<Frame> = None;
        while !self.stop.load(Ordering::Acquire) {
            let paused = self.pause.paused.load(Ordering::Acquire);
            if !paused && let Some(frame) = held.take() {
                let resumed = MonoTime::from_nanos(self.pause.resumed_at.load(Ordering::Relaxed));
                self.encode(&frame, frame.timing.pts.max(resumed))?;
                self.progress.frames.fetch_add(1, Ordering::Relaxed);
            }
            if !paused {
                self.follow_pointer()?;
            }
            match self.capture.frames().recv_timeout(POLL) {
                Ok(frame) if paused => held = Some(frame),
                Ok(frame) => {
                    // Never waits: a busy encoder drops and counts.
                    self.encode(&frame, frame.timing.pts)?;
                    self.progress.frames.fetch_add(1, Ordering::Relaxed);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    end_reason = self.capture.end_reason();
                    self.progress.source_lost.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let packets: Vec<EncodedPacket> = self.encoder.packets().collect();
            for p in &packets {
                if !self.clips_only {
                    write(&mut self.file, p, || backend::avcc(&self.encoder), &self.progress)?;
                }
                let avcc = p.keyframe.then(|| backend::avcc(&self.encoder)).flatten();
                crate::rolling::feed(&mut self.replay, p, avcc);
            }
        }

        drop(held);
        // 2. Capture off: dropping the session returns every buffer.
        drop(self.follow);
        let capture = sum(&self.closed, &self.capture.stats());
        drop(self.capture);
        // 3. Drain: every queued frame is encoded (bounded by the encoder's drain timeout).
        let (rest, encoder) = self.encoder.finish()?;
        for p in &rest {
            if !self.clips_only {
                write(&mut self.file, p, || None, &self.progress)?;
            }
            crate::rolling::feed(&mut self.replay, p, None);
        }
        let last = self.replay.take().filter(|_| !self.clips_only);
        if let Some(Err(e)) = last.map(|r| r.save(&self.replay_out)) {
            tracing::warn!("the replay clip was not saved: {e}");
        }
        let packets_before_keyframe = self.file.before_keyframe;
        // 4. Last fragment written and synced.
        let mux = self.file.finish()?;
        Ok(PumpOutcome {
            capture,
            encoder,
            mux,
            end_reason,
            packets_before_keyframe,
        })
    }
}

impl Pump {
    /// `false` if the encoder was busy.
    fn encode(&mut self, frame: &Frame, pts: MonoTime) -> Result<bool, EngineError> {
        let taken = backend::encode(&mut self.encoder, frame, pts)?;
        if taken {
            self.last = Some(self.last.map_or(pts, |last| last.max(pts)));
        }
        Ok(taken)
    }

    /// Goes on with the display where the pointer is, once it is ready.
    fn follow_pointer(&mut self) -> Result<(), EngineError> {
        let Some(follow) = &mut self.follow else { return Ok(()) };
        let Some(ready) = follow.turn() else { return Ok(()) };
        let time = ready.time(self.last);
        let Some(frame) = &ready.frame else { return Ok(()) };
        // Its only picture, if nothing moves there: when the encoder is
        // busy, the previous display goes on until the next turn.
        if !backend::encode(&mut self.encoder, frame, time)? {
            return Ok(());
        }
        ready.frame = None;
        self.last = Some(time);
        self.progress.frames.fetch_add(1, Ordering::Relaxed);
        if let Some(next) = follow.switched(time) {
            let previous = std::mem::replace(&mut self.capture, next);
            self.closed = sum(&self.closed, &previous.stats());
            crate::follow::close(previous);
        }
        Ok(())
    }
}

fn sum(a: &CaptureStats, b: &CaptureStats) -> CaptureStats {
    CaptureStats {
        delivered: a.delivered + b.delivered,
        dropped_backpressure: a.dropped_backpressure + b.dropped_backpressure,
        pool_starvations: a.pool_starvations + b.pool_starvations,
        resizes: a.resizes + b.resizes,
        callback_errors: a.callback_errors + b.callback_errors,
        last_content_size: b.last_content_size,
    }
}

/// Appends a packet of the screen, and says so.
fn write(
    file: &mut VideoFile,
    packet: &EncodedPacket,
    avcc: impl FnOnce() -> Option<Vec<u8>>,
    progress: &SharedProgress,
) -> Result<(), EngineError> {
    let written = file.write(packet, avcc)?;
    if written == Written::First {
        progress.first_frame_ns.store(packet.pts.as_nanos(), Ordering::Relaxed);
        progress.has_first_frame.store(true, Ordering::Release);
    }
    if written != Written::Skipped {
        progress.packets.fetch_add(1, Ordering::Relaxed);
        progress.bytes.store(file.bytes(), Ordering::Relaxed);
    }
    Ok(())
}

struct SegmentFiles {
    video: BundlePath,
    webcam: BundlePath,
    system: BundlePath,
    microphone: BundlePath,
    events: BundlePath,
    cursors: BundlePath,
    geometry: BundlePath,
}

fn segment_paths(id: SegmentId) -> Result<SegmentFiles, EngineError> {
    let p = |name: &str| BundlePath::new(format!("{id}/{name}")).map_err(|e| EngineError::Internal(e.to_string()));
    Ok(SegmentFiles {
        video: p("screen.mp4")?,
        webcam: p("webcam.mp4")?,
        events: p("input.bin")?,
        cursors: p("cursors/index.json")?,
        geometry: p("geometry.json")?,
        system: p("system.wav")?,
        microphone: p("microphone.wav")?,
    })
}

/// How the project describes the target, and the display it is shown on.
fn describe_target(target: &CaptureTarget) -> Result<(CaptureSource, Option<br_platform::DisplayInfo>), EngineError> {
    #[cfg(target_os = "linux")]
    if let CaptureTarget::Picked(picked) = target {
        let source = match picked.what() {
            br_capture::portal::What::Display => CaptureSource::Display {
                display_id: br_core::DisplayId::new("portal"),
                name: picked.name().to_owned(),
            },
            br_capture::portal::What::Window => CaptureSource::Window {
                title: picked.name().to_owned(),
                executable: None,
            },
        };
        return Ok((source, None));
    }
    let displays = br_platform::list_displays()?;
    match target {
        CaptureTarget::Display(id) => {
            let d = displays.into_iter().find(|d| &d.id == id).ok_or_else(|| {
                EngineError::Capture(br_capture::CaptureError::TargetNotFound(format!("display {id}")))
            })?;
            Ok((
                CaptureSource::Display {
                    display_id: d.id.clone(),
                    name: d.name.clone(),
                },
                Some(d),
            ))
        }
        CaptureTarget::Window(id) => {
            let w = br_platform::list_windows()?
                .into_iter()
                .find(|w| w.id == *id)
                .ok_or_else(|| {
                    EngineError::Capture(br_capture::CaptureError::TargetNotFound(format!("window {id}")))
                })?;
            let display = w
                .display
                .as_ref()
                .and_then(|d| displays.iter().find(|x| &x.id == d).cloned());
            Ok((
                CaptureSource::Window {
                    title: w.title,
                    executable: w.executable,
                },
                display,
            ))
        }
        #[cfg(target_os = "linux")]
        CaptureTarget::Picked(_) => Err(EngineError::Internal("described above".into())),
    }
}
