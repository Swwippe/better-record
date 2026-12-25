//! Playback and recording on the real sound output, with quiet beeps. Only
//! with `BR_TEST_SOUND=1`: it is heard, and needs a sound device.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(clippy::cast_sign_loss, clippy::cast_possible_wrap)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use br_audio::mix::Tracks;
use br_audio::player::{Player, Sound};
use br_audio::recorder::{Input, TrackRecorder};
use br_audio::wav::{WavReader, WavWriter};
use br_core::{MediaTime, MonotonicClock};
use br_platform::SystemClock;
use br_project::schema::AudioStyle;
use br_project::{SegmentId, Timeline};

const RATE: usize = 48_000;

/// A 50 ms beep at each half second.
fn beeps(n: usize) -> f32 {
    let t = (n % (RATE / 2)) as f32 / RATE as f32;
    if t < 0.05 {
        (t * 1000.0 * std::f32::consts::TAU).sin() * 0.02
    } else {
        0.0
    }
}

#[test]
fn what_is_played_is_recorded_in_time() {
    if std::env::var_os("BR_TEST_SOUND").is_none() {
        eprintln!("skipped: BR_TEST_SOUND is not set");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (played, recorded) = (dir.path().join("played.wav"), dir.path().join("recorded.wav"));
    let mut w = WavWriter::create(&played, 2).unwrap();
    w.write(&(0..5 * RATE).flat_map(|n| [beeps(n); 2]).collect::<Vec<_>>())
        .unwrap();
    drop(w);

    let player = Player::spawn().unwrap();
    let recorder = TrackRecorder::prepare(Input::System, &recorded).unwrap();
    let (origin, start) = (SystemClock.now(), Instant::now());
    recorder.begin(origin);
    let sound = Sound {
        tracks: Tracks {
            system: Some(played),
            microphone: None,
        },
        style: AudioStyle::default(),
        timeline: Timeline::new(&[], SegmentId::from_index(0), MediaTime::from_nanos(5_000_000_000)),
    };
    // The video is at 0 when the recording starts.
    player.set(Some(Arc::new(sound)), Some((MediaTime::ZERO, start)));
    std::thread::sleep(Duration::from_millis(4200));
    let end = SystemClock.now();
    recorder.stop(end).unwrap();
    player.release();

    let mut reader = WavReader::open(&recorded).unwrap();
    let expected = end.media_time_since(origin).as_secs_f64() * RATE as f64;
    assert!((reader.frames() as f64 - expected).abs() < 2.0);
    let mut samples = vec![0.0; 2 * 4 * RATE];
    reader.read(0, &mut samples).unwrap();
    let mono: Vec<f32> = samples.iter().step_by(2).copied().collect();
    let score = |lag: i64| {
        (RATE..3 * RATE + RATE / 2)
            .step_by(3)
            .map(|n| mono[(n as i64 + lag) as usize] * beeps(n))
            .sum::<f32>()
    };
    let best = (-4800..=4800).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap();
    eprintln!("recorded {:.1} ms after the picture", best as f64 / 48.0);
    assert!(score(best) > 0.0, "nothing was recorded");
    // Sound effects of the output (equalizers, virtual devices) come before the
    // loopback and add a delay Windows does not report: 25 ms and more.
    assert!(best.abs() < 60 * 48, "{best} samples off");
}
