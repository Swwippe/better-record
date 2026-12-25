//! One export at a time, on its own thread, reported to the page by events.
//!
//! It works on a copy of the project taken when it starts: editing, closing
//! or opening another project meanwhile does not change it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::ErrorCode;
use br_engine::export::{ExportControl, ExportSettings, ExportSource, export};
use br_project::schema::Edit;
use tauri::window::{ProgressBarState, ProgressBarStatus};
use tauri::{AppHandle, Manager, UserAttentionType};
use tauri_specta::Event;

use crate::countdown::Countdown;
use crate::dto::{ExportFinished, ExportProgress};
use crate::error::AppError;
use crate::recording::Recorder;

const PROGRESS_PERIOD: Duration = Duration::from_millis(150);
/// How long closing the app waits for the export to stop and clean up.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// What to export, copied from the open project.
#[derive(Debug, Clone)]
pub struct ExportJob {
    pub source: Arc<ExportSource>,
    pub edit: Arc<Edit>,
    pub settings: ExportSettings,
    pub destination: PathBuf,
}

#[derive(Debug)]
struct Running {
    control: Arc<ExportControl>,
    thread: JoinHandle<()>,
}

#[derive(Debug, Default)]
pub struct Exporter {
    running: Mutex<Option<Running>>,
    /// The last video that was exported whole.
    last: Mutex<Option<PathBuf>>,
}

impl Exporter {
    pub fn is_exporting(&self) -> bool {
        self.lock().as_ref().is_some_and(|r| !r.thread.is_finished())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start(&self, app: &AppHandle, job: ExportJob) -> Result<(), AppError> {
        let mut running = self.lock();
        if running.as_ref().is_some_and(|r| !r.thread.is_finished()) {
            return Err(busy());
        }
        let control = Arc::new(ExportControl::default());
        let thread = std::thread::Builder::new()
            .name("export".into())
            .spawn({
                let (control, app) = (Arc::clone(&control), app.clone());
                move || run(&app, &job, &control)
            })
            .map_err(|e| AppError::internal(format!("cannot start the export: {e}")))?;
        *running = Some(Running { control, thread });
        Ok(())
    }

    pub fn last(&self) -> Option<PathBuf> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The end is still reported, as cancelled.
    pub fn cancel(&self) {
        if let Some(r) = self.lock().as_ref() {
            r.control.cancel();
        }
    }

    /// Cancels, and waits until the unfinished file is gone (bounded).
    pub fn stop(&self) {
        let Some(r) = self.lock().take() else { return };
        r.control.cancel();
        let deadline = Instant::now() + STOP_TIMEOUT;
        while !r.thread.is_finished() {
            if Instant::now() > deadline {
                tracing::error!("the export did not stop in time");
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub fn busy() -> AppError {
    AppError::new(ErrorCode::Internal, "an export is already running")
}

fn run(app: &AppHandle, job: &ExportJob, control: &ExportControl) {
    let start = Instant::now();
    let _awake = br_platform::KeepAwake::new("Better Record is exporting a video", false)
        .inspect_err(|e| tracing::warn!("the computer may go to sleep: {e}"));
    let outcome = std::thread::scope(|scope| {
        let work = scope.spawn(|| export(&job.source, &job.edit, job.settings, &job.destination, control));
        let mut waited = Duration::ZERO;
        let mut shown = None;
        while !work.is_finished() {
            // Both would want the graphics card: the recording goes first.
            let pause = app.state::<Countdown>().is_running() || app.state::<Recorder>().is_recording();
            control.set_paused(pause);
            if pause {
                waited += PROGRESS_PERIOD;
            }
            let percent = report(app, control, start.elapsed().saturating_sub(waited));
            if shown != Some((percent, pause)) {
                shown = Some((percent, pause));
                show_on_icon(app, shown);
            }
            std::thread::sleep(PROGRESS_PERIOD);
        }
        work.join()
    });
    show_on_icon(app, None);
    let path = job.destination.display().to_string();
    let (cancelled, error) = match outcome {
        Ok(Ok(Some(summary))) => {
            let exporter = app.state::<Exporter>();
            *exporter.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(job.destination.clone());
            tracing::info!("exported {path} in {:.1?}: {summary:?}", start.elapsed());
            (false, None)
        }
        Ok(Ok(None)) => (true, None),
        Ok(Err(e)) => (false, Some(AppError::from(e))),
        Err(_) => (false, Some(AppError::internal("the export stopped unexpectedly"))),
    };
    if let Some(e) = &error {
        tracing::error!("exporting {path}: {e}");
    }
    if !cancelled {
        call_back(app);
    }
    let finished = ExportFinished { path, cancelled, error };
    if let Err(e) = finished.emit(app) {
        tracing::warn!("could not send the end of the export: {e}");
    }
}

/// The progress on the app's icon, in the bar of the desktop: percent, and
/// whether the export waits. `None` at the end.
fn show_on_icon(app: &AppHandle, progress: Option<(u32, bool)>) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let (status, progress) = match progress {
        None => (ProgressBarStatus::None, None),
        Some((percent, true)) => (ProgressBarStatus::Paused, Some(u64::from(percent))),
        Some((percent, false)) => (ProgressBarStatus::Normal, Some(u64::from(percent))),
    };
    let state = ProgressBarState {
        status: Some(status),
        progress,
    };
    if let Err(e) = window.set_progress_bar(state) {
        tracing::debug!("the progress is not shown on the icon: {e}");
    }
}

/// The icon calls the user who went to another app.
fn call_back(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main")
        && !window.is_focused().unwrap_or(true)
        && let Err(e) = window.request_user_attention(Some(UserAttentionType::Informational))
    {
        tracing::debug!("the end of the export is not shown on the icon: {e}");
    }
}

/// Tells the page, and returns the percentage.
fn report(app: &AppHandle, control: &ExportControl, elapsed: Duration) -> u32 {
    let (frames, total) = control.progress();
    // An estimate from the first moments would jump around.
    let remaining_ms = (frames > 0 && elapsed > Duration::from_secs(1)).then(|| {
        let left = elapsed.as_millis() * u128::from(total.saturating_sub(frames)) / u128::from(frames);
        u32::try_from(left).unwrap_or(u32::MAX)
    });
    let percent = u32::try_from(u64::from(frames) * 100 / u64::from(total.max(1))).unwrap_or(100);
    let progress = ExportProgress {
        percent,
        remaining_ms,
        paused: control.is_paused(),
    };
    if let Err(e) = progress.emit(app) {
        tracing::warn!("could not send the export's progress: {e}");
    }
    percent
}
