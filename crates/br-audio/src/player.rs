//! Plays the edited sound in time with the preview.
//!
//! The preview's clock leads. The thread works out which moment of the video
//! will be on screen when the samples it writes now come out of the speakers,
//! writes that moment's sound, and corrects the small differences between the
//! two clocks by playing imperceptibly faster or slower.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::MediaTime;
use br_project::Timeline;
use br_project::schema::AudioStyle;

#[cfg(target_os = "linux")]
use crate::linux::output::{Output, Speakers};
#[cfg(target_os = "macos")]
use crate::mac::output::{Output, Speakers};
use crate::mix::Tracks;
use crate::program::Program;
use crate::resample::Resampler;
#[cfg(windows)]
use crate::win::output::{Output, Speakers};
use crate::{AudioError, SAMPLE_RATE, frame_of};

/// Sound written ahead (samples, 70 ms), and how often it is topped up.
const AHEAD: u32 = 3360;
const POLL: Duration = Duration::from_millis(8);
/// Further apart than this (50 ms), the sound jumps to where it should be.
const JUMP: f64 = 2400.0;
/// How often a missing or replaced output is looked for.
const CHECK_PERIOD: Duration = Duration::from_secs(1);
const RELEASE_TIMEOUT: Duration = Duration::from_secs(3);

/// What an open project sounds like.
#[derive(Debug, Clone, PartialEq)]
pub struct Sound {
    pub tracks: Tracks,
    pub style: AudioStyle,
    pub timeline: Timeline,
}

#[derive(Debug, Default)]
struct Wanted {
    sound: Option<Arc<Sound>>,
    /// The position of the edited video at an instant, while it plays.
    playing: Option<(MediaTime, Instant)>,
    shutdown: bool,
    /// The thread has files open.
    holding: bool,
}

#[derive(Debug, Default)]
struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    pub fn spawn() -> Result<Self, AudioError> {
        let shared = Arc::new(Shared::default());
        let thread = std::thread::Builder::new()
            .name("audio-player".into())
            .spawn({
                let shared = Arc::clone(&shared);
                move || run(&shared)
            })
            .map_err(|e| AudioError::Internal(e.to_string()))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// What to play, and where it is if it plays. Never blocks.
    pub fn set(&self, sound: Option<Arc<Sound>>, playing: Option<(MediaTime, Instant)>) {
        let mut w = self.shared.lock();
        w.sound = sound;
        w.playing = playing;
        drop(w);
        self.shared.changed.notify_all();
    }

    /// Stops, and waits until the sound files are closed (bounded).
    pub fn release(&self) {
        self.set(None, None);
        let (w, _) = self
            .shared
            .changed
            .wait_timeout_while(self.shared.lock(), RELEASE_TIMEOUT, |w| w.holding)
            .unwrap_or_else(PoisonError::into_inner);
        if w.holding {
            tracing::error!("the sound files were not closed in time");
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.changed.notify_all();
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("the sound thread panicked");
        }
    }
}

/// The open sound, and how far it is from the picture.
struct Playing {
    sound: Arc<Sound>,
    program: Program,
    resampler: Resampler,
    error: f64,
    /// Set to start again exactly where the picture is.
    jump: bool,
    block: Vec<f32>,
}

impl Playing {
    fn open(sound: Arc<Sound>) -> Result<Self, AudioError> {
        Ok(Self {
            program: Program::open(&sound.tracks, sound.style, &sound.timeline)?,
            sound,
            resampler: Resampler::new(2),
            error: 0.0,
            jump: true,
            block: vec![0.0; 960],
        })
    }

    /// The next `frames` samples, which will be heard with `position` of the
    /// video on screen.
    fn next(&mut self, position: i64, frames: usize, out: &mut Vec<f32>) -> Result<(), AudioError> {
        let off = position as f64 - (self.program.position() as f64 - self.resampler.pending());
        if self.jump || off.abs() > JUMP {
            self.program.seek(position);
            self.resampler.clear();
            self.error = 0.0;
            self.jump = false;
        } else {
            self.error += (off - self.error) * 0.03;
        }
        let step = 1.0 + (self.error / f64::from(SAMPLE_RATE)).clamp(-0.003, 0.003);
        let mut made = 0;
        while made < frames {
            made += self.resampler.pull(step, frames - made, out);
            if made < frames {
                self.program.read(&mut self.block)?;
                self.resampler.push(&self.block);
            }
        }
        Ok(())
    }
}

fn run(shared: &Shared) {
    let speakers = Speakers::new();
    let mut output: Option<Output> = None;
    let mut playing: Option<Playing> = None;
    let mut started: Option<(MediaTime, Instant)> = None;
    let mut checked = Instant::now();
    let mut retry = true;
    let mut samples = Vec::new();
    // Kept from one play to the next, to start at the right place.
    let mut latency = None;
    loop {
        let (sound, clock) = {
            let mut w = shared.lock();
            loop {
                if w.shutdown {
                    return;
                }
                if w.sound.is_none() && playing.take().is_some() || w.holding != playing.is_some() {
                    w.holding = playing.is_some();
                    shared.changed.notify_all();
                }
                if let (Some(sound), Some(clock)) = (&w.sound, w.playing)
                    && !sound.tracks.is_empty()
                {
                    // Claimed before the files are opened.
                    let next = (Arc::clone(sound), clock);
                    w.holding = true;
                    break next;
                }
                // Paused: silence at once.
                output = None;
                started = None;
                w = shared.changed.wait(w).unwrap_or_else(PoisonError::into_inner);
            }
        };
        if let Err(e) = update(&mut playing, &sound) {
            tracing::error!("the sound cannot be played: {e}");
            playing = None;
            // Nothing to do until something changes.
            let w = shared.lock();
            let same = |w: &mut Wanted| {
                !w.shutdown && w.playing == Some(clock) && w.sound.as_ref().is_some_and(|s| Arc::ptr_eq(s, &sound))
            };
            drop(shared.changed.wait_while(w, same));
            continue;
        }
        let Some(p) = &mut playing else { continue };
        if started != Some(clock) {
            started = Some(clock);
            p.jump = true;
            retry = true;
        }
        if checked.elapsed() >= CHECK_PERIOD {
            checked = Instant::now();
            retry = true;
            if output.as_ref().is_some_and(|o| !o.is_default()) {
                output = None;
                latency = None;
            }
        }
        if output.is_none() && std::mem::take(&mut retry) {
            match speakers.open() {
                Ok(o) => output = Some(o),
                Err(e) => tracing::debug!("no sound output: {e}"),
            }
            p.jump = true;
        }
        if let Some(o) = &mut output
            && let Err(e) = top_up(o, p, clock, &mut latency, &mut samples)
        {
            tracing::warn!("sound output lost: {e}");
            output = None;
        }
        // Woken at once by a change.
        let w = shared.lock();
        let unchanged = |w: &mut Wanted| {
            !w.shutdown && w.playing == Some(clock) && w.sound.as_ref().is_some_and(|s| Arc::ptr_eq(s, &sound))
        };
        drop(shared.changed.wait_timeout_while(w, POLL, unchanged));
    }
}

/// Makes `playing` play `sound`, keeping what did not change.
fn update(playing: &mut Option<Playing>, sound: &Arc<Sound>) -> Result<(), AudioError> {
    match playing {
        Some(p) if Arc::ptr_eq(&p.sound, sound) => {}
        Some(p) if p.sound.tracks == sound.tracks && p.sound.timeline == sound.timeline => {
            p.program.set_style(sound.style);
            p.sound = Arc::clone(sound);
        }
        _ => {
            *playing = None;
            *playing = Some(Playing::open(Arc::clone(sound))?);
        }
    }
    Ok(())
}

/// `latency` is the seconds the device adds to what is queued, once known.
fn top_up(
    output: &mut Output,
    playing: &mut Playing,
    clock: (MediaTime, Instant),
    latency: &mut Option<f64>,
    samples: &mut Vec<f32>,
) -> Result<(), AudioError> {
    let queued = output.queued()?;
    let frames = AHEAD.saturating_sub(queued);
    if frames == 0 {
        return Ok(());
    }
    let waiting = f64::from(queued) / f64::from(SAMPLE_RATE);
    if let Some(ahead) = output.ahead()? {
        let now = (ahead - waiting).clamp(0.0, 1.0);
        // What was written before the first measure is late by all of it: start
        // again at the right place rather than catch up over several seconds.
        playing.jump |= latency.is_none();
        // The first measure, or a slow average: it shakes by a few ms.
        *latency = Some(latency.map_or(now, |l| l + (now - l) * 0.02));
    }
    let ahead = Duration::from_secs_f64(waiting + latency.unwrap_or(0.0));
    let heard = (Instant::now() + ahead).saturating_duration_since(clock.1);
    let time = clock
        .0
        .as_nanos()
        .saturating_add(i64::try_from(heard.as_nanos()).unwrap_or(i64::MAX));
    samples.clear();
    playing.next(frame_of(MediaTime::from_nanos(time)), frames as usize, samples)?;
    output.write(samples)
}
