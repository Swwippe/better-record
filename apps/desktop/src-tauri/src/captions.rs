//! Writes down what is said in the open project, on its own thread, and
//! places the webcam from it.
//!
//! The lines are given to the page, which puts them in the project like any
//! other change: they can be undone.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::{ErrorCode, MediaTime};
use br_project::ItemId;
use br_project::input_log::{InputEvent, InputKind};
use br_project::schema::CaptionLine;
use br_speech::model::{self, Model};
use br_speech::{Control, Line, SpeechError, transcribe};
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::countdown::Countdown;
use crate::dto::{CaptionBlock, CaptionsFinished, CaptionsProgress, VoiceModel, WebcamBlock, WebcamPlace, ms};
use crate::error::AppError;
use crate::recording::Recorder;

const PROGRESS_PERIOD: Duration = Duration::from_millis(200);

/// What to listen to, copied from the open project.
#[derive(Debug, Clone)]
pub struct CaptionJob {
    /// The project's folder, to give the lines back to the right one.
    pub project: PathBuf,
    /// In order of preference: the next one is for when nothing is heard.
    pub tracks: Vec<PathBuf>,
    pub model: Model,
    /// Where the models are kept.
    pub models: PathBuf,
    /// `None` to recognise it.
    pub language: Option<String>,
}

#[derive(Debug)]
struct Running {
    control: Arc<Control>,
    thread: JoinHandle<()>,
}

#[derive(Debug, Default)]
pub struct Captioner {
    running: Mutex<Option<Running>>,
}

impl Captioner {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start(&self, app: &AppHandle, job: CaptionJob) -> Result<(), AppError> {
        let mut running = self.lock();
        if running.as_ref().is_some_and(|r| !r.thread.is_finished()) {
            return Err(AppError::new(ErrorCode::Internal, "captions are already being made"));
        }
        let control = Arc::new(Control::default());
        let thread = std::thread::Builder::new()
            .name("captions".into())
            .spawn({
                let (control, app) = (Arc::clone(&control), app.clone());
                move || run(&app, &job, &control)
            })
            .map_err(|e| AppError::internal(format!("cannot start listening: {e}")))?;
        *running = Some(Running { control, thread });
        Ok(())
    }

    /// The end is still reported, as cancelled.
    pub fn cancel(&self) {
        if let Some(r) = self.lock().as_ref() {
            r.control.cancel();
        }
    }
}

fn run(app: &AppHandle, job: &CaptionJob, control: &Arc<Control>) {
    let start = Instant::now();
    let downloading = std::sync::atomic::AtomicBool::new(false);
    let outcome = std::thread::scope(|scope| {
        let work = scope.spawn(|| listen(job, control, &downloading));
        while !work.is_finished() {
            // The recording gets the processor for itself.
            control.set_paused(app.state::<Countdown>().is_running() || app.state::<Recorder>().is_recording());
            let progress = CaptionsProgress {
                percent: control.per_mille() / 10,
                downloading: downloading.load(std::sync::atomic::Ordering::Relaxed),
                paused: control.is_paused(),
            };
            if let Err(e) = progress.emit(app) {
                tracing::warn!("could not send the progress of the captions: {e}");
            }
            std::thread::sleep(PROGRESS_PERIOD);
        }
        work.join()
    });
    let (lines, error) = match outcome {
        Ok(Ok(lines)) => (lines, None),
        Ok(Err(e)) => (None, Some(AppError::from(e))),
        Err(_) => (None, Some(AppError::internal("listening stopped unexpectedly"))),
    };
    match (&lines, &error) {
        (_, Some(e)) => tracing::error!("captions: {e}"),
        // What was said stays out of the log.
        (Some(lines), _) => tracing::info!("{} captions in {:.1?}", lines.len(), start.elapsed()),
        _ => tracing::info!("captions cancelled"),
    }
    let finished = CaptionsFinished {
        project: job.project.display().to_string(),
        lines: lines.map(|l| l.into_iter().map(block).collect()),
        error,
    };
    if let Err(e) = finished.emit(app) {
        tracing::warn!("could not send the captions: {e}");
    }
}

fn block(line: Line) -> CaptionBlock {
    CaptionBlock {
        id: ItemId::new().to_string(),
        start_ms: ms(line.start),
        end_ms: ms(line.end),
        text: line.text,
    }
}

/// `None` when cancelled.
fn listen(
    job: &CaptionJob,
    control: &Arc<Control>,
    downloading: &std::sync::atomic::AtomicBool,
) -> Result<Option<Vec<Line>>, SpeechError> {
    let here = job.model.find(&job.models);
    let path = match here.filter(|p| model::check(job.model, p).is_ok()) {
        Some(path) => path,
        None => {
            downloading.store(true, std::sync::atomic::Ordering::Relaxed);
            let Some(path) = model::download(job.model, &job.models, control)? else {
                return Ok(None);
            };
            downloading.store(false, std::sync::atomic::Ordering::Relaxed);
            path
        }
    };
    let mut lines = Vec::new();
    for track in &job.tracks {
        match transcribe(track, &path, job.language.as_deref(), control)? {
            None => return Ok(None),
            Some(heard) => lines = heard,
        }
        if !lines.is_empty() {
            break;
        }
    }
    Ok(Some(lines))
}

/// The models to choose from, and which are here.
pub fn models(dir: &Path) -> Vec<VoiceModel> {
    [(false, Model::Fast), (true, Model::Precise)]
        .into_iter()
        .map(|(precise, model)| VoiceModel {
            precise,
            megabytes: u32::try_from(model.bytes() / 1_000_000).unwrap_or(u32::MAX),
            downloaded: model.find(dir).is_some(),
        })
        .collect()
}

/// A shorter pause does not end what is being said (ns).
const PAUSE: i64 = 1_500_000_000;
/// The webcam does not come and go for less than this (ns).
const SHORTEST: i64 = 3_000_000_000;
/// The screen matters this long before and after something is done on it (ns).
const BEFORE: i64 = 1_000_000_000;
const AFTER: i64 = 2_500_000_000;
/// The pointer shows something when it goes this far, in widths of the
/// recording, during one stretch.
const SHOWING: f64 = 0.35;

/// Where the webcam goes, from what is said and done: all of the picture for
/// someone who only speaks, beside the screen for someone who points at it,
/// in its corner (nothing is returned) for someone who uses it.
pub fn place_webcam(lines: &[CaptionLine], events: &[InputEvent], width: u32, end: MediaTime) -> Vec<WebcamBlock> {
    let mut spoken: Vec<[i64; 2]> = Vec::new();
    for line in lines {
        let [from, to] = [line.start.as_nanos(), line.end.as_nanos().min(end.as_nanos())];
        match spoken.last_mut() {
            Some(last) if from - last[1] <= PAUSE => last[1] = last[1].max(to),
            _ => spoken.push([from, to]),
        }
    }
    let mut free = Vec::new();
    for [mut from, to] in spoken {
        for event in events.iter().filter(|e| is_use(e.kind)) {
            let at = event.time.as_nanos();
            if at + AFTER <= from {
                continue;
            }
            if at - BEFORE >= to {
                break;
            }
            free.push([from, at - BEFORE]);
            from = at + AFTER;
        }
        free.push([from, to]);
    }
    free.retain(|[from, to]| to - from >= SHORTEST);
    let time = |ns: i64| ms(MediaTime::from_nanos(ns));
    free.into_iter()
        .map(|[from, to]| WebcamBlock {
            id: ItemId::new().to_string(),
            start_ms: time(from),
            end_ms: time(to),
            layout: if travelled(events, from, to) < SHOWING * f64::from(width.max(1)) {
                WebcamPlace::Full
            } else {
                WebcamPlace::Split
            },
        })
        .collect()
}

fn is_use(kind: InputKind) -> bool {
    !matches!(kind, InputKind::Move | InputKind::CursorShape)
}

/// How far the pointer goes between two times, in pixels.
fn travelled(events: &[InputEvent], from: i64, to: i64) -> f64 {
    let moves: Vec<&InputEvent> = events
        .iter()
        .filter(|e| e.kind == InputKind::Move && (from..to).contains(&e.time.as_nanos()))
        .collect();
    moves
        .windows(2)
        .map(|m| f64::from(m[1].x - m[0].x).hypot(f64::from(m[1].y - m[0].y)))
        .sum()
}

#[cfg(test)]
mod tests {
    use br_project::SegmentId;
    use br_project::input_log::{Buttons, Modifiers};

    use super::*;

    fn line(start: i64, end: i64) -> CaptionLine {
        CaptionLine {
            id: ItemId::new(),
            segment: SegmentId::from_index(0),
            start: MediaTime::from_nanos(start * 1_000_000),
            end: MediaTime::from_nanos(end * 1_000_000),
            text: "a".into(),
        }
    }

    fn event(at: i64, kind: InputKind, x: f32) -> InputEvent {
        InputEvent {
            time: MediaTime::from_nanos(at * 1_000_000),
            kind,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id: 0,
            x,
            y: 0.0,
            data: 0,
        }
    }

    #[test]
    fn the_webcam_follows_what_is_said_and_done() {
        // An introduction, a click, a stretch pointing at things, a silence,
        // and one word.
        let lines = [
            line(0, 3000),
            line(3500, 6000),
            line(6000, 20_000),
            line(30_000, 30_500),
        ];
        let events = [
            event(7000, InputKind::Press, 0.0),
            event(12_000, InputKind::Move, 0.0),
            event(13_000, InputKind::Move, 900.0),
        ];
        let blocks = place_webcam(&lines, &events, 1000, MediaTime::from_nanos(31_000_000_000));
        let seen: Vec<_> = blocks.iter().map(|b| (b.start_ms, b.end_ms, b.layout)).collect();
        assert_eq!(seen, [(0, 6000, WebcamPlace::Full), (9500, 20_000, WebcamPlace::Split)]);
        assert!(place_webcam(&[], &events, 1000, MediaTime::from_nanos(1)).is_empty());
    }
}
