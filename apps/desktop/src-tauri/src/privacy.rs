//! Looks for private information in the open project, on its own thread.
//!
//! What is found is given to the page, which proposes to blur it: nothing
//! is hidden without the user.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::{ErrorCode, MediaTime};
use br_engine::playback::VideoPlayback;
use br_gpu::AdapterRequest;
use br_privacy::{Finding, Follower, Kind, Reader, Spot, find};
use br_project::ItemId;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::countdown::Countdown;
use crate::dto::{BlurBlock, PrivacyFinished, PrivacyProgress, PrivateItem, PrivateKind, ms};
use crate::editing::MAX_BLURS;
use crate::error::AppError;
use crate::recording::Recorder;

const PROGRESS_PERIOD: Duration = Duration::from_millis(200);
/// How far apart the pictures looked at are.
const STEP: MediaTime = MediaTime::from_nanos(400_000_000);
/// Letters were typed when this many pixels of a picture are not the same,
/// by this much of one of their colours.
const CHANGED: usize = 24;
const DIFFERENT: u8 = 32;
/// The areas go this far around the text, in parts of its height.
const AROUND: f64 = 0.3;
/// The smallest side of an area, as in the editor (thousandths).
const MIN_SIDE: u32 = 20;
/// They cannot be guessed from their shapes.
const STRENGTH: u32 = 80;

#[derive(Debug, Clone)]
pub struct SearchJob {
    /// The project's folder, to give what is found back to the right one.
    pub project: PathBuf,
    pub video: PathBuf,
    pub duration: MediaTime,
    /// When another display starts being shown, in order.
    pub cuts: Vec<MediaTime>,
}

#[derive(Debug, Default)]
pub struct Control {
    cancelled: AtomicBool,
    paused: AtomicBool,
    percent: AtomicU32,
}

#[derive(Debug)]
struct Running {
    control: Arc<Control>,
    thread: JoinHandle<()>,
}

#[derive(Debug, Default)]
pub struct Searcher(Mutex<Option<Running>>);

impl Searcher {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Running>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start(&self, app: &AppHandle, job: SearchJob) -> Result<(), AppError> {
        let mut running = self.lock();
        if running.as_ref().is_some_and(|r| !r.thread.is_finished()) {
            return Err(AppError::new(
                ErrorCode::Internal,
                "the recording is already being read",
            ));
        }
        let control = Arc::new(Control::default());
        let thread = std::thread::Builder::new()
            .name("privacy".into())
            .spawn({
                let (control, app) = (Arc::clone(&control), app.clone());
                move || run(&app, &job, &control)
            })
            .map_err(|e| AppError::internal(format!("cannot start reading: {e}")))?;
        *running = Some(Running { control, thread });
        Ok(())
    }

    /// The end is still reported, as cancelled.
    pub fn cancel(&self) {
        if let Some(r) = self.lock().as_ref() {
            r.control.cancelled.store(true, Ordering::Relaxed);
        }
    }
}

fn run(app: &AppHandle, job: &SearchJob, control: &Control) {
    let start = Instant::now();
    let outcome = std::thread::scope(|scope| {
        let work = scope.spawn(|| search(&job.video, job.duration, &job.cuts, control));
        while !work.is_finished() {
            // The recording gets the computer for itself.
            let paused = app.state::<Countdown>().is_running() || app.state::<Recorder>().is_recording();
            control.paused.store(paused, Ordering::Relaxed);
            let progress = PrivacyProgress {
                percent: control.percent.load(Ordering::Relaxed),
                paused,
            };
            if let Err(e) = progress.emit(app) {
                tracing::warn!("could not send the progress of the search: {e}");
            }
            std::thread::sleep(PROGRESS_PERIOD);
        }
        work.join()
    });
    let (found, error) = match outcome {
        Ok(Ok(found)) => (found, None),
        Ok(Err(e)) => (None, Some(e)),
        Err(_) => (None, Some(AppError::internal("reading stopped unexpectedly"))),
    };
    match (&found, &error) {
        (_, Some(e)) => tracing::error!("private information: {e}"),
        // What was found stays out of the log.
        (Some(found), _) => tracing::info!("{} private texts in {:.1?}", found.len(), start.elapsed()),
        _ => tracing::info!("search cancelled"),
    }
    let finished = PrivacyFinished {
        project: job.project.display().to_string(),
        found: found.map(items),
        error,
    };
    if let Err(e) = finished.emit(app) {
        tracing::warn!("could not send what was found: {e}");
    }
}

/// Reads the pictures of `video`. `None` when cancelled.
pub fn search(
    video: &Path,
    duration: MediaTime,
    cuts: &[MediaTime],
    control: &Control,
) -> Result<Option<Vec<Finding>>, AppError> {
    let reader = Reader::new()?;
    let mut playback = VideoPlayback::open(video, AdapterRequest::Any)?;
    let mut follower = Follower::default();
    let mut last: Option<(Vec<u8>, Vec<br_privacy::find::Hit>)> = None;
    let times = looks(duration, cuts);
    for (i, &(at, cut)) in times.iter().enumerate() {
        while control.paused.load(Ordering::Relaxed) && !control.cancelled.load(Ordering::Relaxed) {
            std::thread::sleep(PROGRESS_PERIOD);
        }
        if control.cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if cut {
            follower.cut(at);
        }
        let (rgba, width, height) = crate::thumbnail::frame_rgba(&mut playback, at)?;
        // A screen often stays the same: it is not read again.
        let hits = match last.take() {
            Some((before, hits)) if !changed(&before, &rgba) => {
                follower.see(at, &hits);
                // Compared with the picture that was read, or slow changes
                // would never be seen.
                last = Some((before, hits));
                continue;
            }
            _ => {
                let lines = reader.read(&rgba, width, height)?;
                lines.iter().flat_map(|l| find(l)).collect::<Vec<_>>()
            }
        };
        follower.see(at, &hits);
        last = Some((rgba, hits));
        control
            .percent
            .store(u32::try_from(i * 100 / times.len()).unwrap_or(100), Ordering::Relaxed);
    }
    Ok(Some(follower.finish(duration)))
}

/// When to look, in order, and whether another display is shown from there:
/// each one is looked at, however short it stays.
fn looks(duration: MediaTime, cuts: &[MediaTime]) -> Vec<(MediaTime, bool)> {
    let steps = (duration.as_nanos() / STEP.as_nanos()).max(0);
    let mut times: Vec<_> = (0..=steps)
        .map(|i| MediaTime::from_nanos(i * STEP.as_nanos()))
        .filter(|t| !cuts.contains(t))
        .map(|t| (t, false))
        .chain(cuts.iter().filter(|t| **t <= duration).map(|t| (*t, true)))
        .collect();
    times.sort_by_key(|(t, _)| *t);
    times
}

fn changed(before: &[u8], now: &[u8]) -> bool {
    before.len() != now.len()
        || before
            .as_chunks::<4>()
            .0
            .iter()
            .zip(now.as_chunks::<4>().0)
            .filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) >= DIFFERENT))
            .nth(CHANGED)
            .is_some()
}

/// The findings with the areas that hide them. What shows several times is
/// one item, and there are never more areas than a project can have.
fn items(findings: Vec<Finding>) -> Vec<PrivateItem> {
    let mut items: Vec<PrivateItem> = Vec::new();
    let mut room = MAX_BLURS;
    for finding in findings {
        let blurs: Vec<BlurBlock> = finding.spots.iter().filter_map(block).take(room).collect();
        room -= blurs.len();
        if blurs.is_empty() {
            continue;
        }
        let kind = kind(finding.kind);
        match items.iter_mut().find(|i| i.kind == kind && i.text == finding.text) {
            Some(item) => item.blurs.extend(blurs),
            None => items.push(PrivateItem {
                kind,
                text: finding.text,
                blurs,
            }),
        }
    }
    items
}

fn kind(kind: Kind) -> PrivateKind {
    match kind {
        Kind::Email => PrivateKind::Email,
        Kind::Phone => PrivateKind::Phone,
        Kind::Card => PrivateKind::Card,
        Kind::Account => PrivateKind::Account,
        Kind::Password => PrivateKind::Password,
        Kind::Key => PrivateKind::Key,
    }
}

fn block(spot: &Spot) -> Option<BlurBlock> {
    let [left, top, right, bottom] = spot.area.0;
    let around = (bottom - top) * AROUND;
    let side = |low: f64, high: f64| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "kept between 0 and 1000"
        )]
        let [low, high] = [
            ((low - around) * 1000.0).floor().clamp(0.0, 1000.0) as u32,
            ((high + around) * 1000.0).ceil().clamp(0.0, 1000.0) as u32,
        ];
        // As much on both sides.
        let missing = MIN_SIDE.saturating_sub(high - low);
        let low = low.saturating_sub(missing.div_ceil(2)).min(1000 - MIN_SIDE);
        (low, (high.max(low + MIN_SIDE)).min(1000) - low)
    };
    let ((x, width), (y, height)) = (side(left, right), side(top, bottom));
    let (start_ms, end_ms) = (ms(spot.start), ms(MediaTime::from_nanos(spot.end.as_nanos() + 999_999)));
    (start_ms < end_ms).then(|| BlurBlock {
        id: ItemId::new().to_string(),
        start_ms,
        end_ms,
        x,
        y,
        width,
        height,
        strength: STRENGTH,
    })
}

impl From<br_privacy::PrivacyError> for AppError {
    fn from(e: br_privacy::PrivacyError) -> Self {
        Self::new(e.code(), e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use br_privacy::Area;

    use super::*;

    fn spot(area: [f64; 4], from: i64, to: i64) -> Spot {
        Spot {
            start: MediaTime::from_nanos(from * 1_000_000),
            end: MediaTime::from_nanos(to * 1_000_000),
            area: Area(area),
        }
    }

    #[test]
    fn areas_go_around_the_text_and_stay_in_the_picture() {
        let b = block(&spot([0.2, 0.5, 0.4, 0.51], 0, 900)).unwrap();
        assert!(b.x < 200 && b.x + b.width > 400, "{b:?}");
        assert!(b.height == MIN_SIDE && b.y < 500 && b.y + b.height > 510, "{b:?}");
        for area in [[0.0, 0.0, 0.01, 0.01], [0.99, 0.995, 1.0, 1.0], [0.0, 0.0, 1.0, 1.0]] {
            let b = block(&spot(area, 0, 1)).unwrap();
            assert!(b.x + b.width <= 1000 && b.y + b.height <= 1000, "{b:?}");
            assert!(b.width >= MIN_SIDE && b.height >= MIN_SIDE, "{b:?}");
        }
        assert!(block(&spot([0.0; 4], 5, 5)).is_none());
    }

    #[test]
    fn the_same_text_is_one_item_and_there_are_not_too_many_areas() {
        let finding = |text: &str, count: i64| Finding {
            kind: Kind::Email,
            text: text.into(),
            spots: (0..count).map(|i| spot([0.1, 0.1, 0.2, 0.12], i, i + 1)).collect(),
        };
        let found = items(vec![
            finding("a@b.com", 2),
            finding("c@d.com", 1),
            finding("a@b.com", 400),
        ]);
        assert_eq!(found.len(), 2);
        assert_eq!(found.iter().map(|i| i.blurs.len()).sum::<usize>(), MAX_BLURS);
    }

    #[test]
    fn noise_is_not_a_change_and_a_letter_is() {
        let before = vec![100; 4 * 1000];
        let mut now = before.clone();
        now.iter_mut().for_each(|v| *v += 10);
        assert!(!changed(&before, &now));
        now[..4 * 30].fill(200);
        assert!(changed(&before, &now));
    }

    #[test]
    fn each_display_is_looked_at_when_it_comes() {
        let t = |ms: i64| MediaTime::from_nanos(ms * 1_000_000);
        assert_eq!(
            looks(t(900), &[t(400), t(500), t(2000)]),
            [(t(0), false), (t(400), true), (t(500), true), (t(800), false)]
        );
    }

    /// Reads a recording made for this: `BR_TEST_PRIVATE` is its video,
    /// `BR_TEST_PRIVATE_MS` how long it is and `BR_TEST_PRIVATE_CUTS` when
    /// another display comes (nanoseconds, with commas).
    #[test]
    fn a_real_video_is_read() {
        let Some(video) = std::env::var_os("BR_TEST_PRIVATE") else {
            return;
        };
        let started = Instant::now();
        let ms_long = std::env::var("BR_TEST_PRIVATE_MS").map_or(8000, |v| v.parse().unwrap());
        let end = MediaTime::from_nanos(ms_long * 1_000_000);
        let cuts: Vec<_> = std::env::var("BR_TEST_PRIVATE_CUTS")
            .iter()
            .flat_map(|v| v.split(','))
            .map(|v| MediaTime::from_nanos(v.parse().unwrap()))
            .collect();
        let found = search(Path::new(&video), end, &cuts, &Control::default())
            .unwrap()
            .unwrap();
        for f in &found {
            println!("{:?} {:?}", f.kind, f.text);
            for s in &f.spots {
                println!("   {} to {} ms, {:.3?}", ms(s.start), ms(s.end), s.area.0);
            }
        }
        println!("{:.1?}", started.elapsed());
        assert!(!found.is_empty());
        println!("ITEMS {}", serde_json::to_string(&items(found)).unwrap());
    }
}
