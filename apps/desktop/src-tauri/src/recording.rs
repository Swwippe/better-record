//! One recording at a time, driven from the UI.
//!
//! A monitor thread reports progress about four times a second and stops the
//! recording on its own when the source goes away or the pipeline fails.
//! Either way the end is reported once, with a `RecordingFinished` event.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use br_capture::CaptureTarget;
use br_codec::EncoderPreference;
use br_core::{ErrorCode, MediaTime};
use br_engine::session::{MicrophoneChoice, RecordingConfig, RecordingSession, SessionSummary, SoundConfig};
use br_platform::KeepAwake;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::dto::{
    ExportFrameRate, MicrophoneRef, RecordingFinished, RecordingOptions, RecordingProgress, RecordingStarted,
    SoundSources,
};
use crate::error::AppError;

const PROGRESS_PERIOD: Duration = Duration::from_millis(250);
/// Free space needed to start, and below which the recording ends while it
/// can still be completed and opened.
const SPACE_TO_START: u64 = 1024 * 1024 * 1024;
const SPACE_TO_GO_ON: u64 = 400 * 1024 * 1024;

struct Active {
    session: RecordingSession,
    bundle: PathBuf,
    options: RecordingOptions,
    _awake: Option<KeepAwake>,
}

#[derive(Default)]
pub struct Recorder {
    active: Arc<Mutex<Option<Active>>>,
    monitor: Mutex<Option<(Arc<AtomicBool>, JoinHandle<()>)>>,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("recording", &self.is_recording())
            .finish()
    }
}

impl Recorder {
    pub fn is_recording(&self) -> bool {
        lock(&self.active).is_some()
    }

    pub fn start(
        &self,
        app: &AppHandle,
        target: CaptureTarget,
        sound: &SoundSources,
        webcam: Option<String>,
        options: RecordingOptions,
    ) -> Result<RecordingStarted, AppError> {
        let mut active = lock(&self.active);
        if active.is_some() {
            return Err(AppError::new(ErrorCode::Internal, "a recording is already running"));
        }
        let bundle = new_bundle_path(app)?;
        if low_on_space(&bundle, SPACE_TO_START) {
            return Err(AppError::new(
                ErrorCode::Io,
                "Less than 1 GB is free on the disk. Free some space to record.",
            ));
        }
        let session = RecordingSession::start(&RecordingConfig {
            replay_minutes: options.replay_minutes,
            clips_only: None,
            bundle: bundle.clone(),
            target,
            follow_pointer: options.follow_pointer,
            drawing: options.drawing,
            fps: match options.frame_rate {
                ExportFrameRate::Fps30 => 30,
                ExportFrameRate::Fps60 => 60,
            },
            encoder: EncoderPreference::HardwareFirst,
            adapter: None,
            webcam,
            own_shortcut: crate::shortcut::chord(app),
            sound: SoundConfig {
                system: sound.system,
                microphone: match &sound.microphone {
                    MicrophoneRef::None => None,
                    MicrophoneRef::Default => Some(MicrophoneChoice::Default),
                    MicrophoneRef::Device { id } => Some(MicrophoneChoice::Id(id.clone())),
                },
            },
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
        })?;
        tracing::info!("recording to {}", bundle.display());
        *active = Some(Active {
            session,
            bundle: bundle.clone(),
            options,
            _awake: KeepAwake::new("Better Record is recording", true)
                .inspect_err(|e| tracing::warn!("the computer may go to sleep: {e}"))
                .ok(),
        });
        drop(active);

        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("recording-monitor".into())
            .spawn({
                let (active, stop, app) = (Arc::clone(&self.active), Arc::clone(&stop), app.clone());
                move || monitor(&active, &stop, &app)
            })
            .map_err(|e| AppError::internal(e.to_string()))?;
        *lock(&self.monitor) = Some((stop, thread));
        Ok(RecordingStarted {
            bundle: bundle.display().to_string(),
        })
    }

    #[cfg(target_os = "linux")]
    pub fn is_paused(&self) -> bool {
        lock(&self.active).as_ref().is_some_and(|a| a.session.is_paused())
    }

    /// Pauses the recording, or goes on.
    pub fn set_paused(&self, paused: bool) -> Result<(), AppError> {
        lock(&self.active)
            .as_mut()
            .ok_or_else(|| AppError::new(ErrorCode::Internal, "no recording is running"))?
            .session
            .set_paused(paused)?;
        Ok(())
    }

    /// Stops the recording (bounded: see `RecordingSession::stop`) and
    /// reports how it ended.
    pub fn stop(&self, app: &AppHandle) -> Result<RecordingFinished, AppError> {
        self.stop_after(app, MediaTime::from_nanos(0))
    }

    /// The same, where the clicks of the last `stopping` were on the controls.
    pub(crate) fn stop_after(&self, app: &AppHandle, stopping: MediaTime) -> Result<RecordingFinished, AppError> {
        if let Some((stop, thread)) = lock(&self.monitor).take() {
            stop.store(true, Ordering::Release);
            if thread.join().is_err() {
                tracing::error!("the recording monitor panicked");
            }
        }
        let active = lock(&self.active)
            .take()
            .ok_or_else(|| AppError::new(ErrorCode::Internal, "no recording is running"))?;
        Ok(finish(active, app, None, stopping))
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn monitor(active: &Mutex<Option<Active>>, stop: &AtomicBool, app: &AppHandle) {
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(PROGRESS_PERIOD);
        let ended = {
            let guard = lock(active);
            let Some(a) = guard.as_ref() else { return };
            let p = a.session.progress();
            let event = RecordingProgress {
                elapsed_ms: crate::dto::ms(a.session.elapsed()),
                paused: a.session.is_paused(),
                frames: u32::try_from(p.frames).unwrap_or(u32::MAX),
                source_lost: p.source_lost,
                microphone_lost: p.microphone_lost,
                webcam_lost: p.webcam_lost,
            };
            if let Err(e) = event.emit(app) {
                tracing::warn!("could not send recording progress: {e}");
            }
            if low_on_space(&a.bundle, SPACE_TO_GO_ON) {
                Some(Some(AppError::new(ErrorCode::Io, "the disk is almost full")))
            } else {
                (p.source_lost || p.failed).then_some(None)
            }
        };
        if let Some(reason) = ended
            && !stop.load(Ordering::Acquire)
        {
            tracing::warn!("the recording ended on its own (source lost, pipeline error or full disk)");
            let ended = lock(active).take();
            if let Some(a) = ended {
                finish(a, app, reason, MediaTime::from_nanos(0));
            }
            return;
        }
    }
}

/// Whether the disk of `bundle` has less than `needed` left. Unknown is no.
fn low_on_space(bundle: &Path, needed: u64) -> bool {
    bundle
        .parent()
        .and_then(|dir| br_platform::free_space(dir).ok())
        .is_some_and(|free| free < needed)
}

/// Stops `active`, emits `RecordingFinished` and returns it. `reason`: why
/// a recording that is complete ended early.
fn finish(active: Active, app: &AppHandle, reason: Option<AppError>, stopping: MediaTime) -> RecordingFinished {
    let bundle = active.bundle.display().to_string();
    let minimized = active.options.minimize;
    crate::pill::hide(app);
    let event = match active.session.stop() {
        Ok(summary) => {
            // The recording itself is complete: without zooms it still opens.
            if active.options.automatic_zooms
                && let Err(e) = crate::zooms::generate(&active.bundle, stopping)
            {
                tracing::warn!("no automatic zooms: {e}");
            }
            finished(bundle, &summary, reason)
        }
        Err(e) => {
            tracing::error!("recording ended with an error: {e}");
            RecordingFinished {
                bundle,
                duration_ms: 0,
                dropped_frames: 0,
                error: Some(e.into()),
            }
        }
    };
    if let Err(e) = event.emit(app) {
        tracing::warn!("could not send the end of the recording: {e}");
    }
    if minimized {
        crate::show_main_window(app);
    }
    event
}

fn finished(bundle: String, s: &SessionSummary, error: Option<AppError>) -> RecordingFinished {
    let dropped = s.capture.dropped_backpressure + s.encoder.dropped_no_slot;
    tracing::info!(
        "{} pictures recorded, {dropped} dropped ({} by the encoder)",
        s.encoder.packets,
        s.encoder.dropped_no_slot
    );
    // Fewer than one in a hundred cannot be seen.
    let dropped = if dropped * 100 < s.encoder.packets { 0 } else { dropped };
    RecordingFinished {
        bundle,
        duration_ms: crate::dto::ms(s.duration),
        dropped_frames: u32::try_from(dropped).unwrap_or(u32::MAX),
        error,
    }
}

/// `Videos\Better Record\Recording 2026-12-22 at 14.03.11.brec`, numbered
/// if it already exists.
pub(crate) fn new_bundle_path(app: &AppHandle) -> Result<PathBuf, AppError> {
    let dir = crate::library::recordings_dir(app)?;
    std::fs::create_dir_all(&dir).map_err(|e| AppError::new(ErrorCode::Io, format!("{}: {e}", dir.display())))?;
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    let format = time::macros::format_description!("[year]-[month]-[day] at [hour].[minute].[second]");
    let stamp = now.format(&format).map_err(|e| AppError::internal(e.to_string()))?;
    Ok(unique(&dir, &format!("Recording {stamp}")))
}

fn unique(dir: &Path, stem: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.brec"));
    if !first.exists() {
        return first;
    }
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}).brec")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Instant replay with no recording: it watches the main display and keeps only
/// the last minutes, until a clip is asked for.
#[derive(Default)]
pub struct Background(Mutex<Option<(u8, RecordingSession, PathBuf)>>);

impl std::fmt::Debug for Background {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Background").finish_non_exhaustive()
    }
}

impl Background {
    /// Starts, changes or (for 0 minutes) stops it. Says whether it is on.
    pub fn set(&self, app: &AppHandle, minutes: u8) -> Result<bool, AppError> {
        let mut running = lock(&self.0);
        if running.as_ref().is_some_and(|(current, ..)| *current == minutes) {
            return Ok(true);
        }
        end(running.take());
        if minutes == 0 || app.state::<Recorder>().is_recording() {
            return Ok(false);
        }
        let displays = br_platform::list_displays().map_err(|e| AppError::internal(e.to_string()))?;
        let display = displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| displays.first())
            .ok_or_else(|| AppError::internal("no display".to_owned()))?;
        let recordings = new_bundle_path(app)?;
        let clips = recordings.with_file_name("Clips");
        let bundle = std::env::temp_dir().join("better-record-replay.brec");
        // Left by a run that did not close it.
        let _ = std::fs::remove_dir_all(&bundle);
        let start = |microphone| {
            RecordingSession::start(&RecordingConfig {
                replay_minutes: minutes,
                clips_only: Some(clips.clone()),
                bundle: bundle.clone(),
                target: CaptureTarget::Display(display.id.clone()),
                follow_pointer: false,
                drawing: false,
                fps: 60,
                encoder: EncoderPreference::HardwareFirst,
                adapter: None,
                webcam: None,
                own_shortcut: crate::shortcut::chord(app),
                sound: SoundConfig {
                    system: true,
                    microphone,
                },
                app_version: env!("CARGO_PKG_VERSION").to_owned(),
            })
        };
        // A PC with no microphone, or one Windows will not let it use, still
        // gets its clips: with the computer's sound alone.
        let session = match start(Some(MicrophoneChoice::Default)) {
            Ok(session) => session,
            Err(e) => {
                tracing::warn!("instant replay without the microphone: {e}");
                let _ = std::fs::remove_dir_all(&bundle);
                start(None)?
            }
        };
        *running = Some((minutes, session, bundle));
        Ok(true)
    }

    pub fn stop(&self) {
        end(lock(&self.0).take());
    }
}

/// Everything not clipped is thrown away.
fn end(running: Option<(u8, RecordingSession, PathBuf)>) {
    let Some((_, session, bundle)) = running else { return };
    // There is no full video to finish, so what stopping says does not matter.
    if let Err(e) = session.stop() {
        tracing::debug!("closing the background replay: {e}");
    }
    if let Err(e) = std::fs::remove_dir_all(&bundle) {
        tracing::warn!("could not remove the background replay: {e}");
    }
}
